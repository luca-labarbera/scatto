//! Proven uniquely-owned Map update lowering (Release only).
//!
//! `Map` remains an immutable value. This pass marks only existing-key updates
//! whose source map is a local construction with no other observable consumer.
//!
//! The proof is intentionally narrow and fail-closed:
//! - the local is not a parameter or `using` value;
//! - its map and value types are scalar, so no managed reference is hidden;
//! - the first store comes from `map.empty`;
//! - each later store comes from `map.insert(load(same local), ..)`;
//! - every loaded map value has exactly one consumer and it is `map.get` or
//!   `map.insert` for that same local;
//! - no loaded or returned map value escapes through another local, call,
//!   aggregate or return.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Inst, LocalId, LocalKind, Program, Terminator, TypeKind, ValueId};

const MAX_FUNCTION_INSTRUCTIONS: usize = 20_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MapUpdateStats {
    pub candidates: usize,
    pub unique_updates: usize,
}

pub fn mark_unique_map_updates(program: &mut Program) -> MapUpdateStats {
    let mut stats = MapUpdateStats::default();
    let types = program.types.clone();
    for function in &mut program.functions {
        if function
            .blocks
            .iter()
            .map(|block| block.instructions.len())
            .sum::<usize>()
            > MAX_FUNCTION_INSTRUCTIONS
        {
            continue;
        }
        let parameter_locals = function.params.iter().copied().collect::<BTreeSet<_>>();
        let map_locals = function
            .locals
            .iter()
            .filter(|local| {
                !parameter_locals.contains(&local.id)
                    && local.kind != LocalKind::Using
                    && matches!(types.kind(local.ty), TypeKind::Map(..))
            })
            .map(|local| local.id)
            .collect::<BTreeSet<_>>();
        if map_locals.is_empty() {
            continue;
        }

        let unique = proven_unique_maps(&types, function, &map_locals);
        if unique.is_empty() {
            continue;
        }
        stats.candidates += unique.len();
        let mut load_origins = BTreeMap::new();
        for block in &function.blocks {
            for instruction in &block.instructions {
                if let Inst::LoadLocal { result, local } = instruction
                    && unique.contains(local)
                {
                    load_origins.insert(*result, *local);
                }
            }
        }
        for block in &mut function.blocks {
            for instruction in &mut block.instructions {
                let Inst::MapInsert {
                    result,
                    map,
                    key,
                    value,
                } = instruction
                else {
                    continue;
                };
                if load_origins
                    .get(map)
                    .is_some_and(|local| unique.contains(local))
                {
                    *instruction = Inst::MapInsertUnique {
                        result: *result,
                        map: *map,
                        key: *key,
                        value: *value,
                    };
                    stats.unique_updates += 1;
                }
            }
        }
    }
    stats
}

fn proven_unique_maps(
    types: &scatto_hir::TypeTable,
    function: &crate::Function,
    map_locals: &BTreeSet<LocalId>,
) -> BTreeSet<LocalId> {
    let mut definitions = BTreeMap::<ValueId, Inst>::new();
    let mut uses = BTreeMap::<ValueId, Vec<Inst>>::new();
    let mut return_values = BTreeSet::new();
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let Some(result) = instruction_result(instruction) {
                definitions.insert(result, instruction.clone());
            }
            for used in instruction_uses(instruction) {
                uses.entry(used).or_default().push(instruction.clone());
            }
        }
        if let Terminator::Return(Some(value)) = block.terminator {
            return_values.insert(value);
        }
    }

    let mut unique = BTreeSet::new();
    for local in map_locals {
        let Some(map_ty) = function
            .locals
            .iter()
            .find(|candidate| candidate.id == *local)
            .map(|candidate| candidate.ty)
        else {
            continue;
        };
        let TypeKind::Map(key_ty, value_ty) = types.kind(map_ty) else {
            continue;
        };
        let value_kind = types.kind(*value_ty);
        if !types.kind(*key_ty).is_scalar()
            || !value_kind.is_scalar()
            || matches!(value_kind, TypeKind::Unit)
        {
            continue;
        }

        let stores = function
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| match instruction {
                Inst::StoreLocal {
                    local: target,
                    value,
                } if target == local => Some(*value),
                _ => None,
            })
            .collect::<Vec<_>>();
        if stores.len() < 2 {
            continue;
        }

        let mut accepted = true;
        for (index, value) in stores.iter().enumerate() {
            let Some(definition) = definitions.get(value) else {
                accepted = false;
                break;
            };
            match definition {
                Inst::MapEmpty { .. } if index == 0 => {}
                Inst::MapInsert { map, .. } => {
                    let Some(Inst::LoadLocal { local: source, .. }) = definitions.get(map) else {
                        accepted = false;
                        break;
                    };
                    if source != local || return_values.contains(value) {
                        accepted = false;
                        break;
                    }
                }
                _ => {
                    accepted = false;
                    break;
                }
            }
            let value_uses = uses.get(value).map(Vec::as_slice).unwrap_or_default();
            if !matches!(
                value_uses,
                [Inst::StoreLocal {
                    local: target,
                    value: stored,
                }] if target == local && stored == value
            ) {
                accepted = false;
                break;
            }
        }
        if !accepted {
            continue;
        }

        for block in &function.blocks {
            for instruction in &block.instructions {
                let Inst::LoadLocal {
                    result,
                    local: source,
                } = instruction
                else {
                    continue;
                };
                if source != local {
                    continue;
                }
                let value_uses = uses.get(result).map(Vec::as_slice).unwrap_or_default();
                if value_uses.len() != 1 {
                    accepted = false;
                    break;
                }
                let allowed = match &value_uses[0] {
                    Inst::MapInsert {
                        result: inserted,
                        map,
                        ..
                    } => {
                        map == result
                            && !return_values.contains(inserted)
                            && matches!(
                                uses.get(inserted).map(Vec::as_slice),
                                Some([Inst::StoreLocal {
                                    local: target,
                                    value,
                                }]) if target == local && value == inserted
                            )
                    }
                    Inst::MapLen { map, .. }
                    | Inst::MapKeys { map, .. }
                    | Inst::MapGet { map, .. }
                    | Inst::MapContainsKey { map, .. } => map == result,
                    _ => false,
                };
                if !allowed || return_values.contains(result) {
                    accepted = false;
                    break;
                }
            }
            if !accepted {
                break;
            }
        }
        if accepted {
            unique.insert(*local);
        }
    }
    unique
}

pub(crate) fn instruction_result(instruction: &Inst) -> Option<ValueId> {
    match instruction {
        Inst::Const { result, .. }
        | Inst::StringLiteral { result, .. }
        | Inst::LoadLocal { result, .. }
        | Inst::Unary { result, .. }
        | Inst::Binary { result, .. }
        | Inst::CheckedNumeric { result, .. }
        | Inst::Aggregate { result, .. }
        | Inst::Extract { result, .. }
        | Inst::ExtractVariant { result, .. }
        | Inst::DistinctWrap { result, .. }
        | Inst::DistinctUnwrap { result, .. }
        | Inst::Call { result, .. }
        | Inst::TaskCreate { result, .. }
        | Inst::TaskAwait { result, .. }
        | Inst::TaskCombinator { result, .. }
        | Inst::TimeSleep { result, .. }
        | Inst::HttpDefaults { result }
        | Inst::HttpOptions { result, .. }
        | Inst::HttpHeader { result, .. }
        | Inst::HttpWithHeader { result, .. }
        | Inst::HttpSessionOptions { result, .. }
        | Inst::HttpWithRedirectOrigin { result, .. }
        | Inst::HttpRequest { result, .. }
        | Inst::ProcessCall { result, .. }
        | Inst::HttpValue { result, .. }
        | Inst::HttpBody { result, .. }
        | Inst::HttpClose { result, .. }
        | Inst::SqliteCall { result, .. }
        | Inst::HttpResponseHeaderValues { result, .. }
        | Inst::HttpResponseStatus { result, .. }
        | Inst::HttpSessionCreate { result, .. }
        | Inst::HttpStreamNext { result, .. }
        | Inst::HttpStreamStatus { result, .. }
        | Inst::HttpStreamHeaderValues { result, .. }
        | Inst::HttpStreamClose { result, .. }
        | Inst::HttpSessionClose { result, .. }
        | Inst::HttpServerValue { result, .. }
        | Inst::HttpServerStartTask { result, .. }
        | Inst::HttpServerStopTask { result, .. }
        | Inst::HttpServerRunTask { result, .. }
        | Inst::ConsolePrintInt { result, .. }
        | Inst::ConsolePrintString { result, .. }
        | Inst::TextCharCount { result, .. }
        | Inst::TextFromUtf8 { result, .. }
        | Inst::TextDecode { result, .. }
        | Inst::TextToUtf8 { result, .. }
        | Inst::TextSlice { result, .. }
        | Inst::ArrayEmpty { result, .. }
        | Inst::ArrayLen { result, .. }
        | Inst::ArrayGet { result, .. }
        | Inst::ArrayPush { result, .. }
        | Inst::ArraySet { result, .. }
        | Inst::ArraySlice { result, .. }
        | Inst::ArrayReverse { result, .. }
        | Inst::ArrayConcat { result, .. }
        | Inst::MapEmpty { result, .. }
        | Inst::MapLen { result, .. }
        | Inst::MapKeys { result, .. }
        | Inst::MapValues { result, .. }
        | Inst::MapEntries { result, .. }
        | Inst::MapEntryAt { result, .. }
        | Inst::MapGet { result, .. }
        | Inst::MapContainsKey { result, .. }
        | Inst::MapRemove { result, .. }
        | Inst::MapInsert { result, .. }
        | Inst::MapInsertUnique { result, .. }
        | Inst::FsOpen { result, .. }
        | Inst::FsRead { result, .. }
        | Inst::FsReadChunk { result, .. }
        | Inst::ResourceClose { result, .. }
        | Inst::FsWriteAtomic { result, .. }
        | Inst::EnvGet { result, .. }
        | Inst::EnvArgs { result }
        | Inst::PathNormalize { result, .. }
        | Inst::PathJoin { result, .. }
        | Inst::PathParent { result, .. }
        | Inst::PathFileName { result, .. }
        | Inst::PathExtension { result, .. }
        | Inst::PathStem { result, .. }
        | Inst::PathIsAbsolute { result, .. }
        | Inst::TimeMonotonicMs { result }
        | Inst::TimeUnixMs { result }
        | Inst::RandomSecureBytes { result, .. }
        | Inst::JsonParse { result, .. }
        | Inst::JsonDecode { result, .. }
        | Inst::JsonEncode { result, .. }
        | Inst::JsonStringify { result, .. }
        | Inst::CompressCall { result, .. }
        | Inst::JsonField { result, .. }
        | Inst::JsonHasField { result, .. }
        | Inst::JsonArrayLen { result, .. }
        | Inst::JsonObjectLen { result, .. }
        | Inst::JsonObjectKeys { result, .. }
        | Inst::JsonArrayGet { result, .. }
        | Inst::JsonAsString { result, .. }
        | Inst::JsonAsInt { result, .. }
        | Inst::JsonAsBool { result, .. }
        | Inst::JsonAsFloat { result, .. }
        | Inst::JsonIsNull { result, .. }
        | Inst::JsonBuild { result, .. }
        | Inst::TomlParse { result, .. }
        | Inst::TomlGetString { result, .. }
        | Inst::TomlGetInt { result, .. }
        | Inst::TomlGetBool { result, .. }
        | Inst::TomlApplySchema { result, .. }
        | Inst::RegexCompile { result, .. }
        | Inst::RegexIsMatch { result, .. }
        | Inst::RegexFind { result, .. }
        | Inst::RegexReplaceAll { result, .. }
        | Inst::HtmlParse { result, .. }
        | Inst::HtmlSelect { result, .. }
        | Inst::HtmlText { result, .. }
        | Inst::HtmlAttribute { result, .. }
        | Inst::TestAssertEqInt { result, .. }
        | Inst::TestAssertBool { result, .. } => Some(*result),
        Inst::StoreLocal { .. } => None,
    }
}

pub(crate) fn instruction_uses(instruction: &Inst) -> Vec<ValueId> {
    match instruction {
        Inst::Const { .. } | Inst::StringLiteral { .. } | Inst::LoadLocal { .. } => Vec::new(),
        Inst::StoreLocal { value, .. } => vec![*value],
        Inst::Unary { operand, .. } => vec![*operand],
        Inst::Binary { left, right, .. } => vec![*left, *right],
        Inst::DistinctWrap { value, .. } | Inst::DistinctUnwrap { value, .. } => vec![*value],
        Inst::CheckedNumeric { arguments, .. } => arguments.clone(),
        Inst::Aggregate { fields, .. } => fields.clone(),
        Inst::Extract { base, .. } | Inst::ExtractVariant { base, .. } => vec![*base],
        Inst::Call { arguments, .. } | Inst::TaskCreate { arguments, .. } => arguments.clone(),
        Inst::SqliteCall { arguments, .. } => arguments.clone(),
        Inst::TaskAwait { task, .. } => vec![*task],
        Inst::TaskCombinator { first, second, .. } => {
            let mut values = vec![*first];
            values.extend(second.iter().copied());
            values
        }
        Inst::TimeSleep { delay, .. } => vec![*delay],
        Inst::HttpDefaults { .. } => Vec::new(),
        Inst::HttpOptions {
            timeout,
            redirects,
            body_limit,
            ..
        } => vec![*timeout, *redirects, *body_limit],
        Inst::HttpHeader { name, value, .. } => vec![*name, *value],
        Inst::HttpWithHeader {
            options, header, ..
        } => vec![*options, *header],
        Inst::HttpSessionOptions {
            max_idle_connections,
            max_idle_connections_per_host,
            max_idle_age_ms,
            cookie_jar,
            ..
        } => vec![
            *max_idle_connections,
            *max_idle_connections_per_host,
            *max_idle_age_ms,
            *cookie_jar,
        ],
        Inst::HttpWithRedirectOrigin {
            options, origin, ..
        } => vec![*options, *origin],
        Inst::HttpBody {
            response,
            max_bytes,
            ..
        } => vec![*response, *max_bytes],
        Inst::HttpClose { response, .. } => vec![*response],
        Inst::HttpResponseHeaderValues { response, name, .. } => vec![*response, *name],
        Inst::HttpResponseStatus { response, .. } => vec![*response],
        Inst::HttpSessionCreate { options, .. } => vec![*options],
        Inst::HttpRequest {
            session,
            method_and_body,
            url,
            options,
            ..
        } => {
            let mut args = vec![*url, *options];
            args.extend(session);
            if let Some((method, body)) = method_and_body {
                args.extend([*method, *body]);
            }
            args
        }
        Inst::HttpValue { arguments, .. } => arguments.clone(),
        Inst::ProcessCall { arguments, .. } => arguments.to_vec(),
        Inst::HttpStreamNext {
            stream,
            max_chunk_bytes,
            ..
        } => vec![*stream, *max_chunk_bytes],
        Inst::HttpStreamStatus { stream, .. } => vec![*stream],
        Inst::HttpStreamHeaderValues { stream, name, .. } => vec![*stream, *name],
        Inst::HttpStreamClose { stream, .. } => vec![*stream],
        Inst::HttpSessionClose { session, .. } => vec![*session],
        Inst::HttpServerValue { arguments, .. } => arguments.clone(),
        Inst::HttpServerStartTask {
            options, routes, ..
        } => vec![*options, *routes],
        Inst::HttpServerStopTask { server, .. } | Inst::HttpServerRunTask { server, .. } => {
            vec![*server]
        }
        Inst::ConsolePrintInt { argument, .. }
        | Inst::ConsolePrintString { argument, .. }
        | Inst::TextCharCount { argument, .. }
        | Inst::TextFromUtf8 { argument, .. }
        | Inst::TextToUtf8 { argument, .. } => vec![*argument],
        Inst::TextDecode {
            input, encoding, ..
        } => vec![*input, *encoding],
        Inst::TextSlice {
            string, start, end, ..
        } => vec![*string, *start, *end],
        Inst::ArrayEmpty { .. } | Inst::MapEmpty { .. } | Inst::EnvArgs { .. } => Vec::new(),
        Inst::TimeMonotonicMs { .. } | Inst::TimeUnixMs { .. } => Vec::new(),
        Inst::ArrayLen { array, .. } | Inst::ArrayReverse { array, .. } => vec![*array],
        Inst::ArrayConcat { left, right, .. } => vec![*left, *right],
        Inst::MapLen { map, .. } => vec![*map],
        Inst::MapKeys { map, .. } | Inst::MapValues { map, .. } | Inst::MapEntries { map, .. } => {
            vec![*map]
        }
        Inst::ArrayGet { array, index, .. } => vec![*array, *index],
        Inst::ArrayPush { array, value, .. } => vec![*array, *value],
        Inst::ArraySet {
            array,
            index,
            value,
            ..
        } => vec![*array, *index, *value],
        Inst::ArraySlice {
            array, start, end, ..
        } => vec![*array, *start, *end],
        Inst::MapEntryAt { map, index, .. } => vec![*map, *index],
        Inst::MapGet { map, key, .. } => vec![*map, *key],
        Inst::MapContainsKey { map, key, .. } => vec![*map, *key],
        Inst::MapRemove { map, key, .. } => vec![*map, *key],
        Inst::MapInsert {
            map, key, value, ..
        } => vec![*map, *key, *value],
        Inst::FsOpen { path, .. } => vec![*path],
        Inst::FsRead {
            path, max_bytes, ..
        } => vec![*path, *max_bytes],
        Inst::FsReadChunk {
            file, max_bytes, ..
        } => vec![*file, *max_bytes],
        Inst::ResourceClose { resource, .. } => vec![*resource],
        Inst::FsWriteAtomic { path, data, .. } => vec![*path, *data],
        Inst::EnvGet { name, .. } => vec![*name],
        Inst::PathNormalize { input, .. }
        | Inst::PathParent { input, .. }
        | Inst::PathFileName { input, .. }
        | Inst::PathExtension { input, .. }
        | Inst::PathStem { input, .. }
        | Inst::PathIsAbsolute { input, .. } => vec![*input],
        Inst::PathJoin { base, child, .. } => vec![*base, *child],
        Inst::RandomSecureBytes { length, .. } => vec![*length],
        Inst::JsonParse { input, .. } => vec![*input],
        Inst::JsonDecode { input, .. } | Inst::JsonEncode { input, .. } => vec![*input],
        Inst::JsonBuild { arguments, .. } => arguments.clone(),
        Inst::TomlParse { input, .. } => vec![*input],
        Inst::TomlGetString { document, path, .. }
        | Inst::TomlGetInt { document, path, .. }
        | Inst::TomlGetBool { document, path, .. } => vec![*document, *path],
        Inst::TomlApplySchema {
            document, schema, ..
        } => vec![*document, *schema],
        Inst::RegexCompile { source, .. } => vec![*source],
        Inst::RegexIsMatch { pattern, input, .. } => vec![*pattern, *input],
        Inst::RegexFind { pattern, input, .. } => vec![*pattern, *input],
        Inst::RegexReplaceAll {
            pattern,
            input,
            replacement,
            ..
        } => vec![*pattern, *input, *replacement],
        Inst::HtmlParse { input, .. } => vec![*input],
        Inst::HtmlSelect {
            document, selector, ..
        } => vec![*document, *selector],
        Inst::HtmlText { node, .. } => vec![*node],
        Inst::HtmlAttribute { node, name, .. } => vec![*node, *name],
        Inst::JsonStringify { value, .. } => vec![*value],
        Inst::CompressCall {
            input, max_output, ..
        } => vec![*input, *max_output],
        Inst::JsonField { value, name, .. } => vec![*value, *name],
        Inst::JsonHasField { value, name, .. } => vec![*value, *name],
        Inst::JsonArrayLen { value, .. } => vec![*value],
        Inst::JsonObjectLen { value, .. } => vec![*value],
        Inst::JsonObjectKeys { value, .. } => vec![*value],
        Inst::JsonArrayGet { value, index, .. } => vec![*value, *index],
        Inst::JsonAsString { value, .. }
        | Inst::JsonAsInt { value, .. }
        | Inst::JsonAsBool { value, .. }
        | Inst::JsonAsFloat { value, .. }
        | Inst::JsonIsNull { value, .. } => vec![*value],
        Inst::TestAssertEqInt {
            expected, actual, ..
        } => vec![*expected, *actual],
        Inst::MapInsertUnique {
            map, key, value, ..
        } => vec![*map, *key, *value],
        Inst::TestAssertBool { condition, .. } => vec![*condition],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify;

    fn function(source: &str) -> Program {
        let analysis =
            scatto_hir::analyze([scatto_hir::ModuleSource::new("src/main.sctt", source)]);
        let checked = scatto_types::check(&analysis);
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        crate::lower(&checked.program.expect("checked program")).expect("MIR")
    }

    #[test]
    fn marks_only_unaliased_local_existing_updates() {
        let mut program = function(
            "\
import std.map as map

fn main() -> Unit {
    let mut counts = map.empty<Int, Int>()
    counts = map.insert(counts, 1, 2)
    counts = map.insert(counts, 1, 3)
    let _value = map.get(counts, 1)
}
",
        );
        let stats = mark_unique_map_updates(&mut program);
        assert_eq!(stats.candidates, 1);
        assert_eq!(stats.unique_updates, 2);
        assert!(program.functions[0].blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::MapInsertUnique { .. }))
        }));
        verify(&program).expect("marked MIR verifies");
    }

    #[test]
    fn leaves_observable_aliases_on_the_immutable_path() {
        let mut program = function(
            "\
import std.map as map

fn main() -> Unit {
    let mut counts = map.empty<Int, Int>()
    counts = map.insert(counts, 1, 2)
    let before = counts
    counts = map.insert(counts, 1, 3)
    let _a = map.get(before, 1)
    let _b = map.get(counts, 1)
}
",
        );
        let stats = mark_unique_map_updates(&mut program);
        assert_eq!(stats.unique_updates, 0);
        assert!(!program.functions[0].blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::MapInsertUnique { .. }))
        }));
    }

    #[test]
    fn rejects_an_insert_result_observed_through_another_local() {
        let mut program = function(
            "\
import std.map as map

fn main() -> Unit {
    let mut counts = map.empty<Int, Int>()
    let first = map.insert(counts, 1, 2)
    counts = first
    counts = map.insert(counts, 1, 3)
    let _a = map.get(first, 1)
    let _b = map.get(counts, 1)
}
",
        );
        let stats = mark_unique_map_updates(&mut program);
        assert_eq!(stats.unique_updates, 0);
        assert!(!program.functions[0].blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::MapInsertUnique { .. }))
        }));
    }

    #[test]
    fn rejects_insert_result_that_escapes_while_the_source_local_continues() {
        let mut program = function(
            "\
import std.map as map

fn main() -> Unit {
    let mut counts = map.empty<Int, Int>()
    counts = map.insert(counts, 1, 1)
    let snapshot = map.insert(counts, 2, 2)
    counts = map.insert(counts, 1, 3)
    let _observed = map.get(snapshot, 1)
}
",
        );
        let stats = mark_unique_map_updates(&mut program);
        assert_eq!(stats.unique_updates, 0);
        assert!(!program.functions[0].blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::MapInsertUnique { .. }))
        }));
    }

    #[test]
    fn rejects_insert_results_returned_or_escaped_on_branches() {
        let mut program = function(
            "\
import std.map as map

fn return_insert() -> Map<Int, Int> {
    let mut values = map.empty<Int, Int>()
    values = map.insert(values, 1, 1)
    return map.insert(values, 2, 2)
}

fn branch_insert(flag: Bool) -> Unit {
    let mut values = map.empty<Int, Int>()
    values = map.insert(values, 1, 1)
    if flag {
        let snapshot = map.insert(values, 2, 2)
        values = map.insert(values, 1, 3)
        let _observed = map.get(snapshot, 1)
    } else {
        values = map.insert(values, 3, 3)
    }
}

fn main() -> Unit {
    let _returned = return_insert()
    branch_insert(false)
}
",
        );
        let stats = mark_unique_map_updates(&mut program);
        assert_eq!(stats.unique_updates, 0);
        assert!(!program.functions.iter().any(|function| {
            function.blocks.iter().any(|block| {
                block
                    .instructions
                    .iter()
                    .any(|instruction| matches!(instruction, Inst::MapInsertUnique { .. }))
            })
        }));
    }
}
