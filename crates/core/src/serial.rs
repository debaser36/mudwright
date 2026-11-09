//! Generic records for saves (ADR-0011; ENG-SAVE, File format): a closed set of field
//! types, values of those types, the [`Serial`] trait that turns a type into a value and
//! back, and the canonical little-endian encoding of values by their type.
//!
//! [`serial_struct!`] generates [`Serial`] for a struct from its field types, so a struct
//! holding a type outside the closed set, such as a runtime entity ID, doesn't compile.

use std::fmt;

use crate::math::{Quat, Vec2, Vec3, Vec4};

/// A persistent entity ID (ENG-ARCH, Entity identity): the only way a saved value refers to
/// an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct PersistentId(pub u64);

/// A reference to a content entry: its kind and entry ID, independent of any cooked hash.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct EntryRef {
    /// The content kind.
    pub kind: String,
    /// The entry ID.
    pub id: String,
}

/// A reference to an asset by its logical path (ENG-ASSET, Lifetime and memory).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct AssetPath(pub String);

/// A field type of the closed set.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldType {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    String,
    PersistentId,
    EntryRef,
    AssetPath,
    Vec2,
    Vec3,
    Vec4,
    Quat,
    /// A list of one element type.
    List(Box<FieldType>),
    /// Named fields, in declaration order.
    Struct(Vec<(String, FieldType)>),
}

/// A value of a field type. `Absent` marks a field a save lacks, which spawning fills from
/// content (ENG-SAVE, Versioning and migration).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    F32(f32),
    F64(f64),
    String(String),
    PersistentId(PersistentId),
    EntryRef(EntryRef),
    AssetPath(AssetPath),
    Vec2(Vec2),
    Vec3(Vec3),
    Vec4(Vec4),
    Quat(Quat),
    List(Vec<Value>),
    /// Named fields.
    Struct(Vec<(String, Value)>),
    /// A field the save doesn't hold.
    Absent,
}

impl Value {
    /// A struct's field by name.
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Struct(fields) => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Whether any field, at any depth, is absent.
    pub fn has_absent(&self) -> bool {
        match self {
            Value::Absent => true,
            Value::List(items) => items.iter().any(Value::has_absent),
            Value::Struct(fields) => fields.iter().any(|(_, v)| v.has_absent()),
            _ => false,
        }
    }

    /// Fills absent fields from another value of the same type, such as the one content
    /// gives the entity, field by field; where that has none either, the field keeps
    /// `fallback`'s value, the type's default.
    pub fn fill_absent(&mut self, from: Option<&Value>, fallback: &Value) {
        match self {
            Value::Absent => *self = from.unwrap_or(fallback).clone(),
            Value::Struct(fields) => {
                for (name, v) in fields {
                    let f = from.and_then(|f| f.field(name));
                    let d = fallback.field(name).unwrap_or(&Value::Absent);
                    v.fill_absent(f, d);
                }
            }
            _ => {}
        }
    }
}

/// A type with a serialized form of the closed set.
pub trait Serial: Sized {
    /// Its field type.
    fn field_type() -> FieldType;
    /// Its value.
    fn to_value(&self) -> Value;
    /// Back from a value; `None` if the value doesn't fit or holds an absent field.
    fn from_value(value: &Value) -> Option<Self>;
    /// The value of a type's default, for fields content gives no value.
    fn default_value() -> Value;
}

macro_rules! serial_scalar {
    ($($ty:ty => $variant:ident),* $(,)?) => {$(
        impl Serial for $ty {
            fn field_type() -> FieldType {
                FieldType::$variant
            }
            fn to_value(&self) -> Value {
                Value::$variant(self.clone())
            }
            fn from_value(value: &Value) -> Option<Self> {
                match value {
                    Value::$variant(v) => Some(v.clone()),
                    _ => None,
                }
            }
            fn default_value() -> Value {
                Value::$variant(<$ty>::default())
            }
        }
    )*};
}

serial_scalar!(
    bool => Bool, i8 => I8, i16 => I16, i32 => I32, i64 => I64,
    u8 => U8, u16 => U16, u32 => U32, u64 => U64, f32 => F32, f64 => F64,
    String => String, PersistentId => PersistentId, EntryRef => EntryRef,
    AssetPath => AssetPath, Vec2 => Vec2, Vec3 => Vec3, Vec4 => Vec4, Quat => Quat,
);

impl<T: Serial> Serial for Vec<T> {
    fn field_type() -> FieldType {
        FieldType::List(Box::new(T::field_type()))
    }
    fn to_value(&self) -> Value {
        Value::List(self.iter().map(Serial::to_value).collect())
    }
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::List(items) => items.iter().map(T::from_value).collect(),
            _ => None,
        }
    }
    fn default_value() -> Value {
        Value::List(Vec::new())
    }
}

/// Defines a struct and generates its [`Serial`] implementation from its field types.
///
/// ```text
/// serial_struct! {
///     #[derive(Debug, Clone, PartialEq)]
///     pub struct Health { pub current: f32, pub max: f32 }
/// }
/// ```
#[macro_export]
macro_rules! serial_struct {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $( $(#[$fmeta:meta])* $fvis:vis $field:ident : $ty:ty ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis struct $name {
            $( $(#[$fmeta])* $fvis $field : $ty ),*
        }

        impl $crate::serial::Serial for $name {
            fn field_type() -> $crate::serial::FieldType {
                $crate::serial::FieldType::Struct(vec![
                    $( (stringify!($field).to_owned(), <$ty as $crate::serial::Serial>::field_type()) ),*
                ])
            }
            fn to_value(&self) -> $crate::serial::Value {
                $crate::serial::Value::Struct(vec![
                    $( (stringify!($field).to_owned(), $crate::serial::Serial::to_value(&self.$field)) ),*
                ])
            }
            fn from_value(value: &$crate::serial::Value) -> Option<Self> {
                Some(Self {
                    $( $field: <$ty as $crate::serial::Serial>::from_value(value.field(stringify!($field))?)? ),*
                })
            }
            fn default_value() -> $crate::serial::Value {
                $crate::serial::Value::Struct(vec![
                    $( (stringify!($field).to_owned(), <$ty as $crate::serial::Serial>::default_value()) ),*
                ])
            }
        }
    };
}

/// A decoding failure: the bytes don't hold a value of the type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError(pub String);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn put_len(out: &mut Vec<u8>, n: usize) {
    // Lengths of saved data stay far below 4 GiB.
    out.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_len(out, s.len());
    out.extend_from_slice(s.as_bytes());
}

fn put_f32s(out: &mut Vec<u8>, v: &[f32]) {
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
}

/// Encodes a value as its type says: fixed-width little-endian numbers, length-prefixed
/// strings and lists, struct fields in schema order with no names, and a presence byte
/// before each struct field, so absent fields survive. Returns an error for a value that
/// doesn't match the type.
pub fn encode(value: &Value, ty: &FieldType, out: &mut Vec<u8>) -> Result<(), DecodeError> {
    let mismatch = || DecodeError(format!("a value doesn't match its type {ty:?}"));
    match (ty, value) {
        (FieldType::Bool, Value::Bool(b)) => out.push(u8::from(*b)),
        (FieldType::I8, Value::I8(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::I16, Value::I16(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::I32, Value::I32(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::I64, Value::I64(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::U8, Value::U8(v)) => out.push(*v),
        (FieldType::U16, Value::U16(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::U32, Value::U32(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::U64, Value::U64(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::F32, Value::F32(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::F64, Value::F64(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::String, Value::String(s)) => put_str(out, s),
        (FieldType::PersistentId, Value::PersistentId(id)) => {
            out.extend_from_slice(&id.0.to_le_bytes())
        }
        (FieldType::EntryRef, Value::EntryRef(r)) => {
            put_str(out, &r.kind);
            put_str(out, &r.id);
        }
        (FieldType::AssetPath, Value::AssetPath(p)) => put_str(out, &p.0),
        (FieldType::Vec2, Value::Vec2(v)) => put_f32s(out, &v.to_array()),
        (FieldType::Vec3, Value::Vec3(v)) => put_f32s(out, &v.to_array()),
        (FieldType::Vec4, Value::Vec4(v)) => put_f32s(out, &v.to_array()),
        (FieldType::Quat, Value::Quat(q)) => put_f32s(out, &q.to_array()),
        (FieldType::List(elem), Value::List(items)) => {
            put_len(out, items.len());
            for i in items {
                encode(i, elem, out)?;
            }
        }
        (FieldType::Struct(fields), Value::Struct(values)) => {
            for (name, fty) in fields {
                match values.iter().find(|(n, _)| n == name).map(|(_, v)| v) {
                    None | Some(Value::Absent) => out.push(0),
                    Some(v) => {
                        out.push(1);
                        encode(v, fty, out)?;
                    }
                }
            }
        }
        _ => return Err(mismatch()),
    }
    Ok(())
}

/// Reads encoded values.
pub struct Reader<'a> {
    bytes: &'a [u8],
    depth: usize,
}

/// The deepest nesting a decoded value may have.
const MAX_DEPTH: usize = 64;

impl<'a> Reader<'a> {
    /// A reader over bytes.
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, depth: 0 }
    }

    /// The bytes not yet read.
    pub fn rest(&self) -> &'a [u8] {
        self.bytes
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.bytes.len() < n {
            return Err(DecodeError("the data ends early".to_owned()));
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    fn len(&mut self) -> Result<usize, DecodeError> {
        let n = u32::from_le_bytes(self.array()?) as usize;
        if n > self.bytes.len() {
            return Err(DecodeError("a length is larger than the data".to_owned()));
        }
        Ok(n)
    }

    fn string(&mut self) -> Result<String, DecodeError> {
        let n = self.len()?;
        String::from_utf8(self.take(n)?.to_vec())
            .map_err(|_| DecodeError("a string isn't UTF-8".to_owned()))
    }

    fn f32s<const N: usize>(&mut self) -> Result<[f32; N], DecodeError> {
        let mut out = [0f32; N];
        for f in &mut out {
            *f = f32::from_le_bytes(self.array()?);
        }
        Ok(out)
    }

    /// Reads one value of a type.
    pub fn value(&mut self, ty: &FieldType) -> Result<Value, DecodeError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(DecodeError("the value nests too deeply".to_owned()));
        }
        let v = match ty {
            FieldType::Bool => Value::Bool(self.take(1)?[0] != 0),
            FieldType::I8 => Value::I8(i8::from_le_bytes(self.array()?)),
            FieldType::I16 => Value::I16(i16::from_le_bytes(self.array()?)),
            FieldType::I32 => Value::I32(i32::from_le_bytes(self.array()?)),
            FieldType::I64 => Value::I64(i64::from_le_bytes(self.array()?)),
            FieldType::U8 => Value::U8(self.take(1)?[0]),
            FieldType::U16 => Value::U16(u16::from_le_bytes(self.array()?)),
            FieldType::U32 => Value::U32(u32::from_le_bytes(self.array()?)),
            FieldType::U64 => Value::U64(u64::from_le_bytes(self.array()?)),
            FieldType::F32 => Value::F32(f32::from_le_bytes(self.array()?)),
            FieldType::F64 => Value::F64(f64::from_le_bytes(self.array()?)),
            FieldType::String => Value::String(self.string()?),
            FieldType::PersistentId => {
                Value::PersistentId(PersistentId(u64::from_le_bytes(self.array()?)))
            }
            FieldType::EntryRef => Value::EntryRef(EntryRef {
                kind: self.string()?,
                id: self.string()?,
            }),
            FieldType::AssetPath => Value::AssetPath(AssetPath(self.string()?)),
            FieldType::Vec2 => Value::Vec2(Vec2::from_array(self.f32s()?)),
            FieldType::Vec3 => Value::Vec3(Vec3::from_array(self.f32s()?)),
            FieldType::Vec4 => Value::Vec4(Vec4::from_array(self.f32s()?)),
            FieldType::Quat => Value::Quat(Quat::from_array(self.f32s()?)),
            FieldType::List(elem) => {
                let n = self.len()?;
                let mut items = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    items.push(self.value(elem)?);
                }
                Value::List(items)
            }
            FieldType::Struct(fields) => {
                let mut values = Vec::with_capacity(fields.len());
                for (name, fty) in fields {
                    let v = match self.take(1)?[0] {
                        0 => Value::Absent,
                        1 => self.value(fty)?,
                        b => return Err(DecodeError(format!("a presence byte is {b}"))),
                    };
                    values.push((name.clone(), v));
                }
                Value::Struct(values)
            }
        };
        self.depth -= 1;
        Ok(v)
    }
}

/// Decodes one value of a type from bytes holding exactly it.
pub fn decode(bytes: &[u8], ty: &FieldType) -> Result<Value, DecodeError> {
    let mut r = Reader::new(bytes);
    let v = r.value(ty)?;
    if !r.rest().is_empty() {
        return Err(DecodeError("bytes left after the value".to_owned()));
    }
    Ok(v)
}

/// Encodes a field type, for a save's schema table.
pub fn encode_type(ty: &FieldType, out: &mut Vec<u8>) {
    let tag: u8 = match ty {
        FieldType::Bool => 0,
        FieldType::I8 => 1,
        FieldType::I16 => 2,
        FieldType::I32 => 3,
        FieldType::I64 => 4,
        FieldType::U8 => 5,
        FieldType::U16 => 6,
        FieldType::U32 => 7,
        FieldType::U64 => 8,
        FieldType::F32 => 9,
        FieldType::F64 => 10,
        FieldType::String => 11,
        FieldType::PersistentId => 12,
        FieldType::EntryRef => 13,
        FieldType::AssetPath => 14,
        FieldType::Vec2 => 15,
        FieldType::Vec3 => 16,
        FieldType::Vec4 => 17,
        FieldType::Quat => 18,
        FieldType::List(_) => 19,
        FieldType::Struct(_) => 20,
    };
    out.push(tag);
    match ty {
        FieldType::List(elem) => encode_type(elem, out),
        FieldType::Struct(fields) => {
            put_len(out, fields.len());
            for (name, f) in fields {
                put_str(out, name);
                encode_type(f, out);
            }
        }
        _ => {}
    }
}

impl Reader<'_> {
    /// Reads a field type from a schema table.
    pub fn field_type(&mut self) -> Result<FieldType, DecodeError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(DecodeError("a type nests too deeply".to_owned()));
        }
        let t = match self.take(1)?[0] {
            0 => FieldType::Bool,
            1 => FieldType::I8,
            2 => FieldType::I16,
            3 => FieldType::I32,
            4 => FieldType::I64,
            5 => FieldType::U8,
            6 => FieldType::U16,
            7 => FieldType::U32,
            8 => FieldType::U64,
            9 => FieldType::F32,
            10 => FieldType::F64,
            11 => FieldType::String,
            12 => FieldType::PersistentId,
            13 => FieldType::EntryRef,
            14 => FieldType::AssetPath,
            15 => FieldType::Vec2,
            16 => FieldType::Vec3,
            17 => FieldType::Vec4,
            18 => FieldType::Quat,
            19 => FieldType::List(Box::new(self.field_type()?)),
            20 => {
                let n = self.len()?;
                let mut fields = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    let name = self.string()?;
                    fields.push((name, self.field_type()?));
                }
                FieldType::Struct(fields)
            }
            t => return Err(DecodeError(format!("unknown type tag {t}"))),
        };
        self.depth -= 1;
        Ok(t)
    }
}

/// What field matching changed in one value (ENG-SAVE, Versioning and migration).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Matched {
    /// Fields whose type changed and were reset, by path.
    pub reset: Vec<String>,
}

/// Matches a value decoded under the save's type to the build's type, field by field by
/// name: a field the build added is absent, a field it removed is dropped, and a field whose
/// type changed is absent too, reported for a warning. Values of equal types pass through.
pub fn match_fields(value: Value, saved: &FieldType, build: &FieldType) -> (Value, Matched) {
    let mut matched = Matched::default();
    let v = match_inner(value, saved, build, "", &mut matched);
    (v, matched)
}

fn match_inner(
    value: Value,
    saved: &FieldType,
    build: &FieldType,
    path: &str,
    m: &mut Matched,
) -> Value {
    if saved == build {
        return value;
    }
    match (saved, build, value) {
        (FieldType::Struct(sf), FieldType::Struct(bf), Value::Struct(values)) => {
            let mut out = Vec::with_capacity(bf.len());
            for (name, bty) in bf {
                let sub = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}.{name}")
                };
                let found = sf.iter().find(|(n, _)| n == name).and_then(|(_, sty)| {
                    values
                        .iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, v)| (sty, v.clone()))
                });
                let v = match found {
                    None => Value::Absent,
                    Some((_, Value::Absent)) => Value::Absent,
                    Some((sty, v)) => match_inner(v, sty, bty, &sub, m),
                };
                out.push((name.clone(), v));
            }
            Value::Struct(out)
        }
        (FieldType::List(se), FieldType::List(be), Value::List(items)) if compatible(se, be) => {
            Value::List(
                items
                    .into_iter()
                    .map(|i| match_inner(i, se, be, path, m))
                    .collect(),
            )
        }
        _ => {
            m.reset.push(if path.is_empty() {
                "the value".to_owned()
            } else {
                path.to_owned()
            });
            Value::Absent
        }
    }
}

/// Whether a value of one type can be matched into another: equal, or structs, or lists of
/// compatible elements.
fn compatible(a: &FieldType, b: &FieldType) -> bool {
    match (a, b) {
        (FieldType::Struct(_), FieldType::Struct(_)) => true,
        (FieldType::List(x), FieldType::List(y)) => compatible(x, y),
        _ => a == b,
    }
}

#[cfg(test)]
mod tests;
