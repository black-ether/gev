//! Strict arguments for the guarded forms of the native edit tool.

use std::fmt;
use std::marker::PhantomData;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::{present, CreateEdit, EditArguments, ExactEdit, Replacement};

pub(crate) const INSPECT_GUIDANCE: &str =
    "Call inspect with the exact first and last lines of the intended range. Check the preview before mutating.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeEdit {
    pub(crate) source: RangeSource,
    pub(crate) operation: RangeOperation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RangeSource {
    pub(crate) path: String,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RangeOperation {
    Inspect {
        first: String,
        last: String,
    },
    Move {
        proof: Fingerprint,
        destination: Destination,
    },
    Copy {
        proof: Fingerprint,
        destination: Destination,
    },
    Delete {
        proof: Fingerprint,
    },
    Replace {
        proof: Fingerprint,
        new: String,
    },
}

impl RangeOperation {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Inspect { .. } => "inspect",
            Self::Move { .. } => "move",
            Self::Copy { .. } => "copy",
            Self::Delete { .. } => "delete",
            Self::Replace { .. } => "replace_range",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Destination {
    pub(crate) path: String,
    pub(crate) before: usize,
    pub(crate) anchor: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    pub(crate) lines: usize,
    pub(crate) digest: [u8; 16],
}

impl Fingerprint {
    fn parse(token: &str) -> Option<Self> {
        let (version, rest) = token.split_once('.')?;
        let (lines, digest) = rest.split_once('.')?;
        if version != "rf1"
            || !lines.bytes().all(|byte| byte.is_ascii_digit())
            || digest.len() != 32
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        let lines = lines.parse::<std::num::NonZeroUsize>().ok()?.get();
        let digest = u128::from_str_radix(digest, 16).ok()?.to_be_bytes();
        Some(Self { lines, digest })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SourceFields {
    path: String,
    start: usize,
    end: usize,
    #[serde(default, deserialize_with = "present")]
    first: Option<String>,
    #[serde(default, deserialize_with = "present")]
    last: Option<String>,
    #[serde(default, deserialize_with = "proof_string")]
    fingerprint: Option<String>,
}

fn proof_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    present(deserializer).map_err(|_| {
        de::Error::custom(format!(
            "Invalid source.fingerprint. Expected a string containing rf1.<line_count>.<32 hex>. {INSPECT_GUIDANCE}"
        ))
    })
}

/// Force an object even though Serde structs can also deserialize from sequences.
pub(super) struct Object<T>(pub(super) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(Default)]
pub(super) struct EditFields {
    pub(super) op: Option<String>,
    pub(super) path: Option<String>,
    pub(super) content: Option<String>,
    pub(super) edits: Option<Vec<Replacement>>,
    pub(super) files: Option<Vec<ExactEdit>>,
    pub(super) source: Option<SourceFields>,
    pub(super) destination: Option<Destination>,
    pub(super) new: Option<String>,
}

impl EditFields {
    pub(super) fn finish<E: de::Error>(self) -> Result<EditArguments, E> {
        let op = self.op.as_deref().unwrap_or("replace");
        if op == "create" {
            if self.edits.is_some() || self.files.is_some() || self.source.is_some()
                || self.destination.is_some() || self.new.is_some()
            {
                return Err(E::custom(
                    "Create accepts only op, path and content. Send replacements or range operations as separate calls.",
                ));
            }
            return Ok(EditArguments::Create(CreateEdit {
                path: self.path.ok_or_else(|| E::custom("Create requires a path. Name a new file in an existing directory."))?,
                content: self.content.ok_or_else(|| E::custom("Create requires string content. Use an empty string for an empty file."))?,
            }));
        }
        if op == "replace" {
            if self.content.is_some() {
                return Err(E::custom(
                    "To create a file, set op to create and supply only path and content. For exact replacement, remove content and use edits or files.",
                ));
            }
            if self.new.is_some() {
                return Err(E::custom(
                    "found `new` outside \"edits\". Wrap the pair in an \"edits\" array.",
                ));
            }
            forbid_fields(
                op,
                [
                    ("source", self.source.is_some()),
                    ("destination", self.destination.is_some()),
                ],
            )?;
            if let Some(files) = self.files {
                if self.path.is_some() || self.edits.is_some() {
                    return Err(E::custom(
                        "Use either top-level path and edits or a files array with 1–8 entries. Remove the fields from the other form.",
                    ));
                }
                return Ok(EditArguments::Files(files));
            }
            return Ok(EditArguments::Exact(ExactEdit {
                path: self.path.ok_or_else(|| E::missing_field("path"))?,
                edits: self.edits.ok_or_else(|| E::missing_field("edits"))?,
            }));
        }
        if !matches!(op, "inspect" | "move" | "copy" | "delete" | "replace_range") {
            return Err(E::custom(
                "Unknown op. Use replace, create, inspect, move, copy, delete or replace_range.",
            ));
        }

        forbid_fields(
            op,
            [
                ("path", self.path.is_some()),
                ("content", self.content.is_some()),
                ("edits", self.edits.is_some()),
                ("files", self.files.is_some()),
                (
                    "destination",
                    self.destination.is_some() && !matches!(op, "move" | "copy"),
                ),
                ("new", self.new.is_some() && op != "replace_range"),
            ],
        )?;
        let SourceFields {
            path,
            start,
            end,
            first,
            last,
            fingerprint,
        } = self.source.ok_or_else(|| E::missing_field("source"))?;
        let source = RangeSource { path, start, end };
        let operation = if op == "inspect" {
            forbid_fields(op, [("source.fingerprint", fingerprint.is_some())])?;
            RangeOperation::Inspect {
                first: first.ok_or_else(|| E::missing_field("source.first"))?,
                last: last.ok_or_else(|| E::missing_field("source.last"))?,
            }
        } else {
            forbid_fields(
                op,
                [
                    ("source.first", first.is_some()),
                    ("source.last", last.is_some()),
                ],
            )?;
            let proof = fingerprint.ok_or_else(|| {
                E::custom(format!("Missing source.fingerprint. {INSPECT_GUIDANCE}"))
            })?;
            let proof = Fingerprint::parse(&proof).ok_or_else(|| {
                E::custom(format!("Invalid source.fingerprint. Expected rf1.<line_count>.<32 hex>. {INSPECT_GUIDANCE}"))
            })?;
            match op {
                "move" | "copy" => {
                    let destination = self
                        .destination
                        .ok_or_else(|| E::missing_field("destination"))?;
                    if op == "move" {
                        RangeOperation::Move { proof, destination }
                    } else {
                        RangeOperation::Copy { proof, destination }
                    }
                }
                "delete" => RangeOperation::Delete { proof },
                "replace_range" => RangeOperation::Replace {
                    proof,
                    new: self.new.ok_or_else(|| E::missing_field("new"))?,
                },
                _ => unreachable!("range op was validated"),
            }
        };
        Ok(EditArguments::Range(RangeEdit { source, operation }))
    }
}

fn forbid_fields<E: de::Error>(
    op: &str,
    fields: impl IntoIterator<Item = (&'static str, bool)>,
) -> Result<(), E> {
    for (field, present) in fields {
        if present {
            return Err(E::custom(format!(
                "Field `{field}` is not allowed for {op}."
            )));
        }
    }
    Ok(())
}
