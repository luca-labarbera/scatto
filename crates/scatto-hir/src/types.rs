use std::collections::BTreeMap;

use crate::ModuleId;

/// Interned type identity for one analysis session.
///
/// Primitive IDs are stable across sessions. Nominal IDs remain tied to their
/// source declaration; layout equality is never used as type equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Type(u32);

#[allow(non_upper_case_globals)]
impl Type {
    pub const Error: Self = Self(0);
    pub const Unit: Self = Self(1);
    pub const Bool: Self = Self(2);
    pub const I8: Self = Self(3);
    pub const I16: Self = Self(4);
    pub const I32: Self = Self(5);
    pub const I64: Self = Self(6);
    pub const U8: Self = Self(7);
    pub const U16: Self = Self(8);
    pub const U32: Self = Self(9);
    pub const U64: Self = Self(10);
    pub const F32: Self = Self(11);
    pub const F64: Self = Self(12);

    pub const Int: Self = Self::I64;
    pub const Float: Self = Self::F64;

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NominalTypeId {
    module: ModuleId,
    index: u32,
}

impl NominalTypeId {
    pub const fn new(module: ModuleId, index: u32) -> Self {
        Self { module, index }
    }

    pub const fn module(self) -> ModuleId {
        self.module
    }

    pub const fn index(self) -> u32 {
        self.index
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeKind {
    Error,
    Unit,
    Bool,
    Integer {
        bits: u16,
        signed: bool,
    },
    Float {
        bits: u16,
    },
    Tuple(Vec<Type>),
    Option(Type),
    Result(Type, Type),
    Nominal {
        declaration: NominalTypeId,
        arguments: Vec<Type>,
    },
}

impl TypeKind {
    pub const fn is_scalar(&self) -> bool {
        matches!(
            self,
            Self::Unit | Self::Bool | Self::Integer { .. } | Self::Float { .. }
        )
    }

    pub const fn is_integer(&self) -> bool {
        matches!(self, Self::Integer { .. })
    }

    pub const fn is_float(&self) -> bool {
        matches!(self, Self::Float { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeTable {
    kinds: Vec<TypeKind>,
    interned: BTreeMap<TypeKind, Type>,
    nominal_names: BTreeMap<NominalTypeId, String>,
}

impl Default for TypeTable {
    fn default() -> Self {
        let mut table = Self {
            kinds: Vec::new(),
            interned: BTreeMap::new(),
            nominal_names: BTreeMap::new(),
        };
        for (id, kind) in [
            (Type::Error, TypeKind::Error),
            (Type::Unit, TypeKind::Unit),
            (Type::Bool, TypeKind::Bool),
            (
                Type::I8,
                TypeKind::Integer {
                    bits: 8,
                    signed: true,
                },
            ),
            (
                Type::I16,
                TypeKind::Integer {
                    bits: 16,
                    signed: true,
                },
            ),
            (
                Type::I32,
                TypeKind::Integer {
                    bits: 32,
                    signed: true,
                },
            ),
            (
                Type::I64,
                TypeKind::Integer {
                    bits: 64,
                    signed: true,
                },
            ),
            (
                Type::U8,
                TypeKind::Integer {
                    bits: 8,
                    signed: false,
                },
            ),
            (
                Type::U16,
                TypeKind::Integer {
                    bits: 16,
                    signed: false,
                },
            ),
            (
                Type::U32,
                TypeKind::Integer {
                    bits: 32,
                    signed: false,
                },
            ),
            (
                Type::U64,
                TypeKind::Integer {
                    bits: 64,
                    signed: false,
                },
            ),
            (Type::F32, TypeKind::Float { bits: 32 }),
            (Type::F64, TypeKind::Float { bits: 64 }),
        ] {
            table.insert_fixed(id, kind);
        }
        table
    }
}

impl TypeTable {
    pub fn kind(&self, ty: Type) -> &TypeKind {
        &self.kinds[ty.0 as usize]
    }

    pub fn tuple(&mut self, elements: Vec<Type>) -> Type {
        self.intern(TypeKind::Tuple(elements))
    }

    pub fn option(&mut self, payload: Type) -> Type {
        self.intern(TypeKind::Option(payload))
    }

    pub fn result(&mut self, ok: Type, error: Type) -> Type {
        self.intern(TypeKind::Result(ok, error))
    }

    pub fn register_nominal(&mut self, declaration: NominalTypeId, name: String) -> Type {
        self.nominal_names.insert(declaration, name);
        self.nominal(declaration, Vec::new())
    }

    pub fn nominal(&mut self, declaration: NominalTypeId, arguments: Vec<Type>) -> Type {
        self.intern(TypeKind::Nominal {
            declaration,
            arguments,
        })
    }

    pub fn nominal_type(&self, declaration: NominalTypeId) -> Option<Type> {
        self.interned.iter().find_map(|(kind, ty)| {
            matches!(
                kind,
                TypeKind::Nominal {
                    declaration: candidate,
                    arguments,
                } if *candidate == declaration && arguments.is_empty()
            )
            .then_some(*ty)
        })
    }

    pub fn declaration(&self, ty: Type) -> Option<NominalTypeId> {
        match self.kind(ty) {
            TypeKind::Nominal { declaration, .. } => Some(*declaration),
            _ => None,
        }
    }

    pub fn nominal_arguments(&self, ty: Type) -> Option<&[Type]> {
        match self.kind(ty) {
            TypeKind::Nominal { arguments, .. } => Some(arguments),
            _ => None,
        }
    }

    pub fn name(&self, ty: Type) -> String {
        match self.kind(ty) {
            TypeKind::Error => "<error>".to_owned(),
            TypeKind::Unit => "Unit".to_owned(),
            TypeKind::Bool => "Bool".to_owned(),
            TypeKind::Integer { bits, signed } => {
                format!("{}{bits}", if *signed { 'I' } else { 'U' })
            }
            TypeKind::Float { bits } => format!("F{bits}"),
            TypeKind::Tuple(elements) => {
                let elements = elements
                    .iter()
                    .map(|element| self.name(*element))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({elements})")
            }
            TypeKind::Option(payload) => format!("Option<{}>", self.name(*payload)),
            TypeKind::Result(ok, error) => {
                format!("Result<{}, {}>", self.name(*ok), self.name(*error))
            }
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                let name = self
                    .nominal_names
                    .get(declaration)
                    .cloned()
                    .unwrap_or_else(|| format!("<type#{}>", declaration.index()));
                if arguments.is_empty() {
                    name
                } else {
                    let arguments = arguments
                        .iter()
                        .map(|argument| self.name(*argument))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{name}<{arguments}>")
                }
            }
        }
    }

    fn insert_fixed(&mut self, id: Type, kind: TypeKind) {
        let index = id.0 as usize;
        assert_eq!(index, self.kinds.len(), "primitive type IDs are contiguous");
        self.interned.insert(kind.clone(), id);
        self.kinds.push(kind);
    }

    fn intern(&mut self, kind: TypeKind) -> Type {
        if let Some(id) = self.interned.get(&kind) {
            return *id;
        }
        let id = Type(self.kinds.len() as u32);
        self.kinds.push(kind.clone());
        self.interned.insert(kind, id);
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_and_composites_are_canonical() {
        let mut table = TypeTable::default();
        assert_eq!(Type::Int, Type::I64);
        assert_eq!(Type::Float, Type::F64);
        assert_eq!(
            table.tuple(vec![Type::I32, Type::Bool]),
            table.tuple(vec![Type::I32, Type::Bool])
        );
        assert_eq!(table.option(Type::I32), table.option(Type::I32));
        assert_eq!(table.name(Type::Int), "I64");
    }
}
