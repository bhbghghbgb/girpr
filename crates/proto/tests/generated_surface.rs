//! Regression tests for the generated Sophon wire surface.
//!
//! These pin the wire tags, the upstream field names and the serde key set,
//! and that the committed types match the vendored schema field for field.
//! The generated types themselves come from `girpr-proto`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use girpr_proto::*;
use prost::Message as _;
use std::collections::BTreeSet;

/// Tag 6 encodes as `0x30` (field 6, wire type 0). Pin it so a re-tag would
/// change the wire bytes and the passthrough would silently stop matching.
#[test]
fn tag_six_is_the_opaque_uint64_passthrough() {
    let chunk = SophonChunk {
        id: String::new(),
        uncompressed_md5: String::new(),
        offset: 0,
        compressed_size: 0,
        uncompressed_size: 0,
        unknown: 150,
        compressed_md5: String::new(),
    };
    let bytes = chunk.encode_to_vec();
    assert_eq!(bytes, vec![0x30, 0x96, 0x01]);
    let back = SophonChunk::decode(bytes.as_slice()).unwrap();
    assert_eq!(back.unknown, 150);
}

/// The delete half is what a version-upgrade stale-file sweep reads. Pin
/// its nested wire keys as literal bytes so a re-tag cannot silently change
/// the layout, then round-trip the path through prost.
#[test]
fn patch_manifest_delete_tag_round_trips() {
    let manifest = SophonPatchManifest {
        patch_files: vec![],
        delete_tags: vec![SophonPatchDeleteTag {
            tag: "5.0.0".into(),
            delete_collection: Some(SophonPatchDeleteFileCollection {
                delete_files: vec![SophonPatchDeleteFile {
                    file: "assets/old.dat".into(),
                    size: 42,
                    md5: "abc".into(),
                }],
            }),
        }],
        patch_mode: 0,
    };
    let bytes = manifest.encode_to_vec();
    let mut expected = vec![
        0x12, 0x22, // delete_tags (field 2), 34 bytes
        0x0a, 0x05, b'5', b'.', b'0', b'.', b'0', // tag (field 1)
        0x12, 0x19, // delete_collection (field 2), 25 bytes
        0x0a, 0x17, // delete_files (field 1), 23 bytes
        0x0a, 0x0e, // file (field 1), 14 bytes
    ];
    expected.extend_from_slice(b"assets/old.dat");
    expected.extend_from_slice(&[
        0x10, 0x2a, // size (field 2, varint), 42
        0x1a, 0x03, b'a', b'b', b'c', // md5 (field 3)
    ]);
    assert_eq!(bytes, expected, "nested field keys are byte-critical");

    let back = SophonPatchManifest::decode(bytes.as_slice()).unwrap();
    assert_eq!(back, manifest);
    assert_eq!(
        back.delete_tags[0]
            .delete_collection
            .as_ref()
            .unwrap()
            .delete_files[0]
            .file,
        "assets/old.dat"
    );
}

/// The full-decode dump keys are upstream's names: `chunk_files` and
/// `unknown` (opaque tag 6), with the folder/file discriminator under the
/// serde key `type`. The serde keys and the wire tag of `chunk_files` are
/// pinned together.
#[test]
fn dump_keys_chunk_files_and_unknown_match_upstream() {
    let manifest = SophonChunkManifest {
        chunk_files: vec![SophonChunkFile {
            file: "a.dat".into(),
            chunks: vec![SophonChunk {
                id: String::new(),
                uncompressed_md5: String::new(),
                offset: 0,
                compressed_size: 0,
                uncompressed_size: 0,
                unknown: 150,
                compressed_md5: String::new(),
            }],
            r#type: 0,
            size: 0,
            md5: String::new(),
        }],
    };

    let bytes = manifest.encode_to_vec();
    assert_eq!(bytes[0], 0x0a, "chunk_files stays field 1, wire type 2");

    let json = serde_json::to_value(&manifest).expect("serialize dump");
    let chunk_files = json.get("chunk_files").expect("upstream dump key");
    assert!(json.get("chuncks").is_none());
    let entry = &chunk_files[0];
    assert_eq!(entry["type"], serde_json::json!(0));
    assert!(entry.get("is_folder").is_none());
    let chunk = &entry["chunks"][0];
    assert_eq!(chunk["unknown"], serde_json::json!(150));
    assert!(
        chunk.get("unknown_field6").is_none(),
        "the pre-bump key must not leak into schema v4 dumps"
    );
}

/// Every generated message contributes keys to the full-decode dump.
/// Compare *names only*, as an order-independent set: values, key order
/// and JSON spacing are not contracts. The listing is deliberate — a
/// message added to the vendored schema needs a row here.
#[test]
fn every_generated_message_has_a_frozen_serde_key_set() {
    fn key_set<T: serde::Serialize>(message: &T) -> BTreeSet<String> {
        let value = serde_json::to_value(message).expect("serialize generated message");
        value
            .as_object()
            .expect("a generated message is a JSON object")
            .keys()
            .cloned()
            .collect()
    }

    fn assert_keys<T: serde::Serialize>(message: &T, expected: &[&str]) {
        let expected: BTreeSet<String> = expected.iter().map(|key| (*key).into()).collect();
        assert_eq!(key_set(message), expected);
    }

    assert_keys(&SophonChunkManifest::default(), &["chunk_files"]);
    assert_keys(
        &SophonChunkFile::default(),
        &["file", "chunks", "type", "size", "md5"],
    );
    assert_keys(
        &SophonChunk::default(),
        &[
            "id",
            "uncompressed_md5",
            "offset",
            "compressed_size",
            "uncompressed_size",
            "unknown",
            "compressed_md5",
        ],
    );
    assert_keys(
        &SophonPatchManifest::default(),
        &["patch_files", "delete_tags", "patch_mode"],
    );
    assert_keys(
        &SophonPatchFile::default(),
        &["file", "size", "md5", "diffs"],
    );
    assert_keys(&SophonDiffInfo::default(), &["tag", "diff_file"]);
    assert_keys(
        &SophonDiffFile::default(),
        &[
            "id",
            "tag",
            "build_id",
            "diff_file_size",
            "diff_file_md5",
            "diff_offset",
            "diff_length",
            "original_file_name",
            "original_file_size",
            "original_file_md5",
        ],
    );
    assert_keys(
        &SophonPatchDeleteTag::default(),
        &["tag", "delete_collection"],
    );
    assert_keys(
        &SophonPatchDeleteFileCollection::default(),
        &["delete_files"],
    );
    assert_keys(&SophonPatchDeleteFile::default(), &["file", "size", "md5"]);
}

/// One field of the vendored schema, as parsed from `proto/Sophon.proto`.
#[derive(Debug, PartialEq, Eq)]
struct SchemaField {
    ty: String,
    name: String,
    tag: u64,
    repeated: bool,
}

/// One parsed message: its name and its fields in declaration order.
type ParsedMessage = (String, Vec<SchemaField>);

/// One expected field: (type, name, tag, repeated).
type ExpectedField = (&'static str, &'static str, u64, bool);

/// One expected message: its name and its fields in declaration order.
type ExpectedMessage = (&'static str, &'static [ExpectedField]);

/// The schema the committed types were generated from: message name, then
/// each field's (type, name, tag, repeated) in declaration order. A schema
/// change updates `proto/Sophon.proto`, `src/generated.rs` (see its header)
/// and this table together; the drift test below fails while any two
/// disagree.
const EXPECTED_SCHEMA: &[ExpectedMessage] = &[
    (
        "SophonChunkManifest",
        &[("SophonChunkFile", "chunk_files", 1, true)],
    ),
    (
        "SophonChunkFile",
        &[
            ("string", "file", 1, false),
            ("SophonChunk", "chunks", 2, true),
            ("int32", "type", 3, false),
            ("int64", "size", 4, false),
            ("string", "md5", 5, false),
        ],
    ),
    (
        "SophonChunk",
        &[
            ("string", "id", 1, false),
            ("string", "uncompressed_md5", 2, false),
            ("int64", "offset", 3, false),
            ("int64", "compressed_size", 4, false),
            ("int64", "uncompressed_size", 5, false),
            ("uint64", "unknown", 6, false),
            ("string", "compressed_md5", 7, false),
        ],
    ),
    (
        "SophonPatchManifest",
        &[
            ("SophonPatchFile", "patch_files", 1, true),
            ("SophonPatchDeleteTag", "delete_tags", 2, true),
            ("int32", "patch_mode", 3, false),
        ],
    ),
    (
        "SophonPatchFile",
        &[
            ("string", "file", 1, false),
            ("int64", "size", 2, false),
            ("string", "md5", 3, false),
            ("SophonDiffInfo", "diffs", 4, true),
        ],
    ),
    (
        "SophonDiffInfo",
        &[
            ("string", "tag", 1, false),
            ("SophonDiffFile", "diff_file", 2, false),
        ],
    ),
    (
        "SophonDiffFile",
        &[
            ("string", "id", 1, false),
            ("string", "tag", 2, false),
            ("string", "build_id", 3, false),
            ("int64", "diff_file_size", 4, false),
            ("string", "diff_file_md5", 5, false),
            ("int64", "diff_offset", 6, false),
            ("int64", "diff_length", 7, false),
            ("string", "original_file_name", 8, false),
            ("int64", "original_file_size", 9, false),
            ("string", "original_file_md5", 10, false),
        ],
    ),
    (
        "SophonPatchDeleteTag",
        &[
            ("string", "tag", 1, false),
            (
                "SophonPatchDeleteFileCollection",
                "delete_collection",
                2,
                false,
            ),
        ],
    ),
    (
        "SophonPatchDeleteFileCollection",
        &[("SophonPatchDeleteFile", "delete_files", 1, true)],
    ),
    (
        "SophonPatchDeleteFile",
        &[
            ("string", "file", 1, false),
            ("int64", "size", 2, false),
            ("string", "md5", 3, false),
        ],
    ),
];

/// Parse the message and field declarations out of the vendored schema.
///
/// Deliberately narrow: it understands the declaration shapes this vendored
/// file uses (`[repeated] <type> <name> = <tag>;` inside `message` blocks,
/// with `//` comments) and panics on anything else, so a schema construct
/// this parser does not understand fails the test instead of drifting past
/// the guard unnoticed.
fn parse_vendored_schema(text: &str) -> Vec<ParsedMessage> {
    let mut messages: Vec<ParsedMessage> = Vec::new();
    let mut current: Option<ParsedMessage> = None;
    for raw_line in text.lines() {
        let line = raw_line.split("//").next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix("message ") {
            let parts: Vec<&str> = header.split_whitespace().collect();
            assert_eq!(
                parts.len(),
                2,
                "unrecognised message header in vendored schema: {line:?}"
            );
            assert_eq!(
                parts[1], "{",
                "unrecognised message header in vendored schema: {line:?}"
            );
            assert!(
                current.is_none(),
                "message header inside a message in vendored schema: {line:?}"
            );
            current = Some((parts[0].to_string(), Vec::new()));
            continue;
        }
        if line == "}" {
            let finished = current
                .take()
                .expect("closing brace with no open message in vendored schema");
            messages.push(finished);
            continue;
        }
        match &mut current {
            Some((_, fields)) => {
                let body = line.strip_suffix(';').unwrap_or_else(|| {
                    panic!("unrecognised field line in vendored schema: {line:?}")
                });
                let parts: Vec<&str> = body.split_whitespace().collect();
                let (repeated, start) = match parts.first() {
                    Some(&"repeated") => (true, 1),
                    Some(&"optional") => (false, 1),
                    _ => (false, 0),
                };
                assert_eq!(
                    parts.len(),
                    start + 4,
                    "unrecognised field line in vendored schema: {line:?}"
                );
                assert_eq!(
                    parts[start + 2],
                    "=",
                    "unrecognised field line in vendored schema: {line:?}"
                );
                let tag: u64 = parts[start + 3].parse().unwrap_or_else(|_| {
                    panic!("unrecognised field tag in vendored schema: {line:?}")
                });
                fields.push(SchemaField {
                    ty: parts[start].to_string(),
                    name: parts[start + 1].to_string(),
                    tag,
                    repeated,
                });
            }
            None => {
                assert!(
                    line.starts_with("syntax")
                        || line.starts_with("package")
                        || line.starts_with("option"),
                    "unsupported top-level construct in vendored schema: {line:?}"
                );
            }
        }
    }
    assert!(current.is_none(), "vendored schema ends inside a message");
    messages
}

/// The wire type the expected table claims for one field type: scalar
/// varints are wire type 0, everything else this schema uses (strings and
/// nested messages, repeated or not) is length-delimited.
fn expected_wire_type(ty: &str) -> u64 {
    match ty {
        "bool" | "int32" | "int64" | "uint64" => 0,
        _ => 2,
    }
}

/// One populated message's observable surface: its serde key set and the
/// (field number, wire type) pairs its encoding carries, in encoding order.
struct PopulatedSurface {
    name: &'static str,
    keys: BTreeSet<String>,
    wire: Vec<(u64, u64)>,
}

fn populated_surface<T>(name: &'static str, message: &T) -> PopulatedSurface
where
    T: serde::Serialize + prost::Message,
{
    let value = serde_json::to_value(message).expect("serialize generated message");
    let object = value
        .as_object()
        .expect("a generated message is a JSON object");
    let keys = object.keys().cloned().collect();
    let bytes = message.encode_to_vec();
    let mut wire = Vec::new();
    let mut pos = 0;
    while let Some(field) = next_wire_field(&bytes, &mut pos) {
        wire.push((field.number, field.wire_type));
    }
    PopulatedSurface { name, keys, wire }
}

/// The committed types and the vendored schema must describe the same
/// messages: the schema as written in `proto/Sophon.proto`, the expected
/// table above, and every populated message's serde keys and wire tags all
/// have to agree. Editing the schema without regenerating `src/generated.rs`
/// (or editing the generated types without the schema) breaks the agreement
/// and fails here: to change the layout, update all three together (see the
/// header of `src/generated.rs`).
#[test]
fn committed_types_match_the_vendored_schema() {
    let schema_text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/proto/Sophon.proto"))
            .expect("read vendored schema");
    let parsed = parse_vendored_schema(&schema_text);
    let expected: Vec<ParsedMessage> = EXPECTED_SCHEMA
        .iter()
        .map(|(name, fields)| {
            (
                (*name).to_string(),
                fields
                    .iter()
                    .map(|(ty, field_name, tag, repeated)| SchemaField {
                        ty: (*ty).to_string(),
                        name: (*field_name).to_string(),
                        tag: *tag,
                        repeated: *repeated,
                    })
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        parsed, expected,
        "proto/Sophon.proto has drifted from the expected schema table; \
         regenerate src/generated.rs (see its header) and update the table together"
    );

    // Every field is populated with a non-default value, so its tag appears
    // in the encoding; int64 fields carry a value past the int32 range.
    let chunk = || SophonChunk {
        id: "x".into(),
        uncompressed_md5: "x".into(),
        offset: 3_000_000_000,
        compressed_size: 3_000_000_000,
        uncompressed_size: 3_000_000_000,
        unknown: 3_000_000_000,
        compressed_md5: "x".into(),
    };
    let chunk_file = || SophonChunkFile {
        file: "x".into(),
        chunks: vec![chunk()],
        r#type: 0x40,
        size: 3_000_000_000,
        md5: "x".into(),
    };
    let patch = || SophonDiffFile {
        id: "x".into(),
        tag: "x".into(),
        build_id: "x".into(),
        diff_file_size: 3_000_000_000,
        diff_file_md5: "x".into(),
        diff_offset: 3_000_000_000,
        diff_length: 3_000_000_000,
        original_file_name: "x".into(),
        original_file_size: 3_000_000_000,
        original_file_md5: "x".into(),
    };
    let patch_info = || SophonDiffInfo {
        tag: "x".into(),
        diff_file: Some(patch()),
    };
    let delete_file = || SophonPatchDeleteFile {
        file: "x".into(),
        size: 3_000_000_000,
        md5: "x".into(),
    };
    let surfaces = vec![
        populated_surface(
            "SophonChunkManifest",
            &SophonChunkManifest {
                chunk_files: vec![chunk_file()],
            },
        ),
        populated_surface("SophonChunkFile", &chunk_file()),
        populated_surface("SophonChunk", &chunk()),
        populated_surface(
            "SophonPatchManifest",
            &SophonPatchManifest {
                patch_files: vec![SophonPatchFile {
                    file: "x".into(),
                    size: 3_000_000_000,
                    md5: "x".into(),
                    diffs: vec![patch_info()],
                }],
                delete_tags: vec![SophonPatchDeleteTag {
                    tag: "x".into(),
                    delete_collection: Some(SophonPatchDeleteFileCollection {
                        delete_files: vec![delete_file()],
                    }),
                }],
                patch_mode: 3,
            },
        ),
        populated_surface(
            "SophonPatchFile",
            &SophonPatchFile {
                file: "x".into(),
                size: 3_000_000_000,
                md5: "x".into(),
                diffs: vec![patch_info()],
            },
        ),
        populated_surface("SophonDiffInfo", &patch_info()),
        populated_surface("SophonDiffFile", &patch()),
        populated_surface(
            "SophonPatchDeleteTag",
            &SophonPatchDeleteTag {
                tag: "x".into(),
                delete_collection: Some(SophonPatchDeleteFileCollection {
                    delete_files: vec![delete_file()],
                }),
            },
        ),
        populated_surface(
            "SophonPatchDeleteFileCollection",
            &SophonPatchDeleteFileCollection {
                delete_files: vec![delete_file()],
            },
        ),
        populated_surface("SophonPatchDeleteFile", &delete_file()),
    ];

    let expected_names: Vec<&str> = EXPECTED_SCHEMA.iter().map(|(name, _)| *name).collect();
    let surface_names: Vec<&str> = surfaces.iter().map(|surface| surface.name).collect();
    assert_eq!(
        surface_names, expected_names,
        "the populated surfaces must cover exactly the expected messages; \
         a schema message with no populated surface (or a stale one) \
         means the schema and the committed types have drifted"
    );

    for surface in &surfaces {
        let (_, fields) = EXPECTED_SCHEMA
            .iter()
            .find(|(name, _)| *name == surface.name)
            .expect("surface name is one of the expected messages");
        let expected_keys: BTreeSet<String> = fields
            .iter()
            .map(|(_, name, _, _)| (*name).to_string())
            .collect();
        assert_eq!(
            surface.keys, expected_keys,
            "{} serde keys disagree with the expected schema table",
            surface.name
        );
        let expected_wire: Vec<(u64, u64)> = fields
            .iter()
            .map(|(ty, _, tag, _)| (*tag, expected_wire_type(ty)))
            .collect();
        assert_eq!(
            surface.wire, expected_wire,
            "{} wire tags or wire types disagree with the expected schema table",
            surface.name
        );
    }
}
