use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Service {
    pub schema_version: u32,
    pub service: String,
    pub version: String,
    pub types: Vec<Named>,
    pub operations: Vec<Operation>,
}

impl Service {
    pub fn normalize(&mut self) {
        self.types.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        for named in &mut self.types {
            match &mut named.shape {
                Shape::Record { fields } => fields.sort_unstable_by(|a, b| a.name.cmp(&b.name)),
                Shape::Enum { variants } => variants.sort_unstable_by(|a, b| a.tag.cmp(&b.tag)),
                Shape::Scalar { .. } => {}
            }
        }
        self.operations.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        for operation in &mut self.operations {
            operation
                .parameters
                .sort_unstable_by(|a, b| (a.location, &a.name).cmp(&(b.location, &b.name)));
            operation
                .responses
                .sort_unstable_by_key(|response| response.status);
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Named {
    pub name: String,
    #[serde(flatten)]
    pub shape: Shape,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Shape {
    Record {
        fields: Vec<Field>,
    },
    Enum {
        variants: Vec<Variant>,
    },
    Scalar {
        base: Base,
        constraints: Constraints,
    },
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Base {
    String,
    I32,
    I64,
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub(crate) struct Constraints {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_int: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_int: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_utf8_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_utf8_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Wire,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Variant {
    pub tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Wire>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Wire {
    Bool,
    String,
    I32,
    I64,
    F64,
    Bytes,
    Ref { name: String },
    Array { item: Box<Wire> },
    Map { item: Box<Wire> },
    Option { item: Box<Wire> },
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub fn openapi_key(self) -> &'static str {
        match self {
            Self::Get => "get",
            Self::Post => "post",
            Self::Put => "put",
            Self::Patch => "patch",
            Self::Delete => "delete",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Security {
    Public,
    Bearer,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Location {
    Path,
    Query,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Operation {
    pub id: String,
    pub method: Method,
    pub path: String,
    pub security: Security,
    pub parameters: Vec<Parameter>,
    pub body: Option<Wire>,
    pub responses: Vec<Response>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Parameter {
    pub name: String,
    pub location: Location,
    pub required: bool,
    #[serde(rename = "type")]
    pub ty: Wire,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Response {
    pub status: u16,
    pub body: Option<Wire>,
}
