use std::mem::size_of;

use scatto_abi::json_decode as abi;

use crate::{runtime_failure, validate_task_root_descriptor};

#[derive(Clone, Copy)]
pub(super) struct Node {
    pub kind: u8,
    pub size: usize,
    pub count: usize,
    pub list: usize,
    pub object: usize,
    pub arg: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Field<'a> {
    pub name: &'a [u8],
    pub offset: usize,
    pub node: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Variant<'a> {
    pub name: &'a [u8],
    pub fields: usize,
    pub count: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Descriptor<'a> {
    bytes: &'a [u8],
    pub root: usize,
}

pub(super) struct DecodeDescriptor {
    pub root_descriptor: usize,
    pub size: usize,
    pub align: usize,
    pub ok_offset: usize,
    pub error_offset: usize,
}

impl<'a> Descriptor<'a> {
    /// # Safety
    ///
    /// `pointer` must refer to the complete live compiler-emitted descriptor,
    /// including the bytes named by its length and its relocated descriptors.
    pub unsafe fn read(pointer: *const u8) -> Self {
        if pointer.is_null() || !(pointer as usize).is_multiple_of(8) {
            invalid();
        }
        // SAFETY: the caller guarantees that the full fixed header is readable.
        let header = unsafe { std::slice::from_raw_parts(pointer, abi::HEADER_SIZE) };
        let length = word(header, 8);
        if number::<4>(header, 0) != abi::MAGIC.to_le_bytes()
            || number::<2>(header, 4) != abi::VERSION.to_le_bytes()
            || number::<2>(header, 6) != [0; 2]
            || !(abi::HEADER_SIZE + abi::NODE_SIZE..=abi::MAX_SIZE).contains(&length)
        {
            invalid();
        }
        // SAFETY: the caller guarantees the complete blob is readable. Its
        // checked length fits the supported descriptor format.
        let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
        Self {
            bytes,
            root: word(header, 12),
        }
    }

    pub fn decode_result(self) -> DecodeDescriptor {
        let descriptor = DecodeDescriptor {
            root_descriptor: address(self.bytes, 16),
            size: word(self.bytes, 24),
            align: word(self.bytes, 28),
            ok_offset: word(self.bytes, 32),
            error_offset: word(self.bytes, 36),
        };
        let root = self.node(self.root);
        if descriptor.size > abi::MAX_SIZE
            || !descriptor.align.is_power_of_two()
            || descriptor.align > 16
            || !descriptor.size.is_multiple_of(descriptor.align)
            || descriptor.ok_offset < size_of::<u32>()
            || descriptor.error_offset < size_of::<u32>()
            || !descriptor.error_offset.is_multiple_of(8)
            || !fits(descriptor.size, descriptor.ok_offset, root.size)
            || !fits(descriptor.size, descriptor.error_offset, 16)
            || !validate_task_root_descriptor(
                descriptor.root_descriptor,
                descriptor.size,
                descriptor.align,
            )
        {
            invalid();
        }
        descriptor
    }

    pub fn node(self, offset: usize) -> Node {
        if !offset.is_multiple_of(8) {
            invalid();
        }
        let bytes = self.region(offset, abi::NODE_SIZE);
        let node = Node {
            kind: bytes[0],
            size: word(bytes, 4),
            count: word(bytes, 8),
            list: word(bytes, 12),
            object: address(bytes, 16),
            arg: word(bytes, 24),
        };
        if bytes[1..4] != [0; 3]
            || word(bytes, 28) != 0
            || node.size > abi::MAX_SIZE
            || node.count > abi::MAX_SIZE
        {
            invalid();
        }
        node
    }

    pub fn fields(self, offset: usize, count: usize) -> impl Iterator<Item = Field<'a>> {
        self.table(offset, count, abi::FIELD_SIZE)
            .map(move |bytes| Field {
                name: self.name(bytes),
                offset: word(bytes, 8),
                node: word(bytes, 12),
            })
    }

    pub fn variants(self, offset: usize, count: usize) -> impl Iterator<Item = Variant<'a>> {
        self.table(offset, count, abi::VARIANT_SIZE)
            .map(move |bytes| Variant {
                name: self.name(bytes),
                count: word(bytes, 8),
                fields: word(bytes, 12),
            })
    }

    pub fn constraints(
        self,
        offset: usize,
        count: usize,
    ) -> impl Iterator<Item = (u8, i128, i128)> {
        self.table(offset, count, abi::CONSTRAINT_SIZE)
            .map(|bytes| {
                if bytes[1..8] != [0; 7] {
                    invalid();
                }
                (
                    bytes[0],
                    i128::from_le_bytes(number(bytes, 8)),
                    i128::from_le_bytes(number(bytes, 24)),
                )
            })
    }

    fn name(self, record: &[u8]) -> &'a [u8] {
        let length = word(record, 4);
        if length == 0 {
            return &[];
        }
        let name = self.region(word(record, 0), length);
        if std::str::from_utf8(name).is_err() {
            invalid();
        }
        name
    }

    fn table(self, offset: usize, count: usize, stride: usize) -> std::slice::ChunksExact<'a, u8> {
        if count == 0 {
            return [].chunks_exact(stride);
        }
        if !offset.is_multiple_of(4) {
            invalid();
        }
        let length = count.checked_mul(stride).unwrap_or_else(|| invalid());
        self.region(offset, length).chunks_exact(stride)
    }

    fn region(self, offset: usize, length: usize) -> &'a [u8] {
        if offset < abi::HEADER_SIZE || !fits(self.bytes.len(), offset, length) {
            invalid();
        }
        &self.bytes[offset..offset + length]
    }
}

pub(super) fn fits(size: usize, offset: usize, length: usize) -> bool {
    offset <= size && length <= size - offset
}

pub(super) fn invalid() -> ! {
    runtime_failure("scatto runtime: malformed typed JSON descriptor\n")
}

fn word(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes(number(bytes, offset)) as usize
}

fn address(bytes: &[u8], offset: usize) -> usize {
    usize::try_from(u64::from_le_bytes(number(bytes, offset))).unwrap_or_else(|_| invalid())
}

fn number<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    bytes
        .get(offset..offset + N)
        .and_then(|part| part.try_into().ok())
        .unwrap_or_else(|| invalid())
}
