use super::*;

crate::serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Npc {
        pub name: String,
        pub health: f32,
        pub target: PersistentId,
        pub home: EntryRef,
        pub mesh: AssetPath,
        pub position: Vec3,
        pub facing: Quat,
        pub path: Vec<Vec2>,
        pub flags: Vec<u8>,
        pub level: i64,
        pub awake: bool,
    }
}

fn npc() -> Npc {
    Npc {
        name: "Ilse".to_owned(),
        health: 37.5,
        target: PersistentId(1 << 63 | 42),
        home: EntryRef {
            kind: "place".to_owned(),
            id: "smithy".to_owned(),
        },
        mesh: AssetPath("chars/ilse.glb".to_owned()),
        position: Vec3::new(1.0, -2.5, 3999.0),
        facing: Quat::from_rotation_y(1.0),
        path: vec![Vec2::new(0.0, 1.0), Vec2::new(2.0, 3.0)],
        flags: vec![1, 2, 3],
        level: -7,
        awake: true,
    }
}

#[test]
fn every_field_type_round_trips() {
    let n = npc();
    let ty = Npc::field_type();
    let mut bytes = Vec::new();
    encode(&n.to_value(), &ty, &mut bytes).unwrap();
    let back = Npc::from_value(&decode(&bytes, &ty).unwrap()).unwrap();
    assert_eq!(back, n);
    // The type itself round-trips through a schema table.
    let mut tb = Vec::new();
    encode_type(&ty, &mut tb);
    assert_eq!(Reader::new(&tb).field_type().unwrap(), ty);
}

#[test]
fn encoding_is_little_endian_and_fixed_width() {
    let mut out = Vec::new();
    encode(&Value::U32(0x0102_0304), &FieldType::U32, &mut out).unwrap();
    encode(&Value::F32(1.0), &FieldType::F32, &mut out).unwrap();
    assert_eq!(out, [4, 3, 2, 1, 0, 0, 0x80, 0x3f]);
    // Equal values give equal bytes.
    let (mut a, mut b) = (Vec::new(), Vec::new());
    encode(&npc().to_value(), &Npc::field_type(), &mut a).unwrap();
    encode(&npc().to_value(), &Npc::field_type(), &mut b).unwrap();
    assert_eq!(a, b);
}

#[test]
fn damaged_bytes_fail_to_decode() {
    let ty = Npc::field_type();
    let mut bytes = Vec::new();
    encode(&npc().to_value(), &ty, &mut bytes).unwrap();
    for cut in [0, 1, 7, bytes.len() - 1] {
        assert!(decode(&bytes[..cut], &ty).is_err(), "cut at {cut}");
    }
    // A list length larger than the data.
    let mut list = Vec::new();
    list.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode(&list, &FieldType::List(Box::new(FieldType::U8))).is_err());
    assert!(encode(&Value::Bool(true), &FieldType::U8, &mut Vec::new()).is_err());
}

fn s(fields: &[(&str, FieldType)]) -> FieldType {
    FieldType::Struct(
        fields
            .iter()
            .map(|(n, t)| ((*n).to_owned(), t.clone()))
            .collect(),
    )
}

fn v(fields: &[(&str, Value)]) -> Value {
    Value::Struct(
        fields
            .iter()
            .map(|(n, x)| ((*n).to_owned(), x.clone()))
            .collect(),
    )
}

#[test]
fn fields_match_by_name_across_schema_changes() {
    let saved = s(&[
        ("hp", FieldType::F32),
        ("name", FieldType::String),
        ("old", FieldType::U8),
        ("mood", FieldType::U8),
    ]);
    let build = s(&[
        ("name", FieldType::String),
        ("hp", FieldType::F32),
        ("mood", FieldType::String),
        ("armor", FieldType::F32),
    ]);
    let value = v(&[
        ("hp", Value::F32(5.0)),
        ("name", Value::String("a".to_owned())),
        ("old", Value::U8(1)),
        ("mood", Value::U8(2)),
    ]);
    // The saved bytes, decoded under the saved type, then matched to the build's.
    let mut bytes = Vec::new();
    encode(&value, &saved, &mut bytes).unwrap();
    let (matched, report) = match_fields(decode(&bytes, &saved).unwrap(), &saved, &build);
    assert_eq!(
        matched,
        v(&[
            ("name", Value::String("a".to_owned())),
            ("hp", Value::F32(5.0)),
            ("mood", Value::Absent),
            ("armor", Value::Absent),
        ])
    );
    assert_eq!(report.reset, ["mood"]);
    // Absent fields survive encoding, and take content's value, or the default, at spawn.
    let mut again = Vec::new();
    encode(&matched, &build, &mut again).unwrap();
    let mut back = decode(&again, &build).unwrap();
    assert!(back.has_absent());
    let content = v(&[("armor", Value::F32(3.0))]);
    let defaults = v(&[
        ("name", Value::String(String::new())),
        ("hp", Value::F32(0.0)),
        ("mood", Value::String("calm".to_owned())),
        ("armor", Value::F32(0.0)),
    ]);
    back.fill_absent(Some(&content), &defaults);
    assert_eq!(back.field("armor"), Some(&Value::F32(3.0)));
    assert_eq!(back.field("mood"), Some(&Value::String("calm".to_owned())));
    assert!(!back.has_absent());
}
