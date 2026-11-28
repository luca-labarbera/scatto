use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

use scatto_hir::Type;

use crate::layout::Layouts;
use crate::model::{
    ASYNC_FRAME_HEADER_SIZE, ASYNC_FRAME_MAX_ALIGN, ASYNC_FRAME_VERSION, AsyncFrame,
    AsyncFrameField, AsyncFrameFieldKind, AsyncResumePoint, Function, Inst, Terminator,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    NotAsync,
    MissingPayloadLayout(Type),
    InvalidPayloadType(Type),
    PayloadFieldsMismatch,
    MissingFieldOffset,
    InvalidAlignment(usize),
    SizeOverflow,
    SizeLimit,
    MultipleAwaitsInBlock,
    CheckpointBlockHasInstructions,
    ResumeCountOverflow,
}

impl fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAsync => formatter.write_str("frame requested for a synchronous function"),
            Self::MissingPayloadLayout(ty) => {
                write!(formatter, "task payload type {ty:?} has no native layout")
            }
            Self::InvalidPayloadType(ty) => {
                write!(formatter, "task payload type {ty:?} has no field layout")
            }
            Self::PayloadFieldsMismatch => {
                formatter.write_str("task payload fields do not match result and parameters")
            }
            Self::MissingFieldOffset => formatter.write_str("frame field has no layout offset"),
            Self::InvalidAlignment(align) => {
                write!(
                    formatter,
                    "frame alignment {align} is not a supported power of two"
                )
            }
            Self::SizeOverflow => formatter.write_str("frame size overflowed"),
            Self::SizeLimit => formatter.write_str("frame exceeds the 1 MiB task payload limit"),
            Self::MultipleAwaitsInBlock => {
                formatter.write_str("async block contains more than one resume point")
            }
            Self::CheckpointBlockHasInstructions => {
                formatter.write_str("async checkpoint block must be empty")
            }
            Self::ResumeCountOverflow => {
                formatter.write_str("async frame resume state count exceeds u32")
            }
        }
    }
}

impl Error for FrameError {}

pub(crate) fn describe(
    function: &Function,
    payload: Type,
    layouts: &Layouts,
) -> Result<AsyncFrame, FrameError> {
    if !function.is_async {
        return Err(FrameError::NotAsync);
    }
    let payload_layout = layouts
        .layout(payload)
        .ok_or(FrameError::MissingPayloadLayout(payload))?;
    let payload_fields = layouts
        .fields(payload)
        .ok_or(FrameError::InvalidPayloadType(payload))?;
    let expected_fields = 1usize
        .checked_add(function.signature.parameters.len())
        .ok_or(FrameError::SizeOverflow)?;
    if payload_fields.len() != expected_fields
        || payload_fields.first().copied() != Some(function.signature.return_type)
    {
        return Err(FrameError::PayloadFieldsMismatch);
    }

    let mut fields = Vec::with_capacity(expected_fields + 4 + function.locals.len());
    let result_offset = layouts
        .field_offset(payload, 0)
        .ok_or(FrameError::MissingFieldOffset)?;
    fields.push(AsyncFrameField {
        offset: result_offset,
        ty: function.signature.return_type,
        kind: AsyncFrameFieldKind::Result,
    });

    let parameter_ids = function.params.iter().copied().collect::<BTreeSet<_>>();
    for (index, local_id) in function.params.iter().enumerate() {
        let local = function
            .locals
            .get(local_id.as_u32() as usize)
            .filter(|local| local.id == *local_id)
            .ok_or(FrameError::PayloadFieldsMismatch)?;
        let payload_index = index.checked_add(1).ok_or(FrameError::SizeOverflow)?;
        if payload_fields.get(payload_index).copied() != Some(local.ty) {
            return Err(FrameError::PayloadFieldsMismatch);
        }
        fields.push(AsyncFrameField {
            offset: layouts
                .field_offset(payload, payload_index)
                .ok_or(FrameError::MissingFieldOffset)?,
            ty: local.ty,
            kind: AsyncFrameFieldKind::Parameter { local: *local_id },
        });
    }

    let mut frame_align = payload_layout.align().max(8);
    let mut local_layouts = Vec::new();
    for local in &function.locals {
        if parameter_ids.contains(&local.id) {
            continue;
        }
        let layout = layouts
            .layout(local.ty)
            .ok_or(FrameError::MissingPayloadLayout(local.ty))?;
        frame_align = frame_align.max(layout.align());
        local_layouts.push((local.id, local.ty, layout));
    }
    if !frame_align.is_power_of_two() || frame_align > ASYNC_FRAME_MAX_ALIGN {
        return Err(FrameError::InvalidAlignment(frame_align));
    }

    let source_end = align_up(payload_layout.size(), frame_align)?;
    for index in 0u8..4 {
        let relative = usize::from(index)
            .checked_mul(4)
            .ok_or(FrameError::SizeOverflow)?;
        fields.push(AsyncFrameField {
            offset: source_end
                .checked_add(relative)
                .ok_or(FrameError::SizeOverflow)?,
            ty: Type::U32,
            kind: AsyncFrameFieldKind::Header { index },
        });
    }
    let mut cursor = source_end
        .checked_add(ASYNC_FRAME_HEADER_SIZE)
        .ok_or(FrameError::SizeOverflow)?;
    for (local_id, ty, layout) in local_layouts {
        cursor = align_up(cursor, layout.align())?;
        fields.push(AsyncFrameField {
            offset: cursor,
            ty,
            kind: AsyncFrameFieldKind::Local { local: local_id },
        });
        cursor = cursor
            .checked_add(layout.size())
            .ok_or(FrameError::SizeOverflow)?;
    }
    let size = align_up(cursor, frame_align)?;
    if size > Layouts::max_size() {
        return Err(FrameError::SizeLimit);
    }

    let mut resume_points = Vec::new();
    for block in &function.blocks {
        let mut awaits = block
            .instructions
            .iter()
            .filter(|instruction| matches!(instruction, Inst::TaskAwait { .. }));
        if awaits.next().is_none() {
            continue;
        }
        if awaits.next().is_some() {
            return Err(FrameError::MultipleAwaitsInBlock);
        }
        let state = u32::try_from(resume_points.len())
            .ok()
            .and_then(|state| state.checked_add(1))
            .ok_or(FrameError::ResumeCountOverflow)?;
        resume_points.push(AsyncResumePoint {
            state,
            block: block.id,
            instruction: 0,
        });
    }
    for block in &function.blocks {
        if !matches!(block.terminator, Terminator::Checkpoint { .. }) {
            continue;
        }
        if !block.instructions.is_empty() {
            return Err(FrameError::CheckpointBlockHasInstructions);
        }
        let state = u32::try_from(resume_points.len())
            .ok()
            .and_then(|state| state.checked_add(1))
            .ok_or(FrameError::ResumeCountOverflow)?;
        resume_points.push(AsyncResumePoint {
            state,
            block: block.id,
            instruction: 0,
        });
    }
    let resume_state_count =
        u32::try_from(resume_points.len()).map_err(|_| FrameError::ResumeCountOverflow)?;

    Ok(AsyncFrame {
        version: ASYNC_FRAME_VERSION,
        payload,
        size,
        align: frame_align,
        source_end,
        result_offset,
        resume_state_count,
        fields,
        resume_points,
    })
}

fn align_up(value: usize, align: usize) -> Result<usize, FrameError> {
    value
        .checked_add(align.saturating_sub(1))
        .map(|value| value & !(align.saturating_sub(1)))
        .ok_or(FrameError::SizeOverflow)
}
