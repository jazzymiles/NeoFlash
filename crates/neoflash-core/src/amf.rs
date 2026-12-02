//! Bounded AMF value codec, independently implemented from Adobe's AMF0 (June 2006)
//! and AMF3 (January 2013) specifications. No packet envelope or class loading.
//! Graph references are separate from AMF0/AMF3 wire reference tables.
//! Native AMF0 SOL slot numbering also follows the independently inspected,
//! pinned Ruffle fixture/flash-lso writer evidence in tests/fixtures/sol/provenance.json.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_AMF_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_AMF_JSON_BYTES: usize = 64 * 1024 * 1024;
const MAX_ITEMS: usize = 100_000;
const MAX_DEPTH: usize = 128;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum AmfValue {
    Undefined,
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Ref(usize),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AmfNode {
    Object {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_name: Option<String>,
        entries: Vec<(String, AmfValue)>,
    },
    Array {
        dense: Vec<AmfValue>,
        entries: Vec<(String, AmfValue)>,
        /// AMF0 ECMA-array header hint, not an allocation size or an AMF3 length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amf0_length: Option<u32>,
    },
    Date {
        milliseconds: String,
    },
    Bytes {
        base64: String,
    },
    Xml {
        text: String,
    },
    XmlDocument {
        text: String,
    },
    VectorInt {
        fixed: bool,
        values: Vec<i32>,
    },
    VectorUint {
        fixed: bool,
        values: Vec<u32>,
    },
    VectorNumber {
        fixed: bool,
        values: Vec<String>,
    },
    VectorObject {
        fixed: bool,
        #[serde(default)]
        type_name: String,
        values: Vec<AmfValue>,
    },
    Dictionary {
        weak_keys: bool,
        entries: Vec<(AmfValue, AmfValue)>,
    },
    Externalizable {
        class_name: String,
        base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ext_token: Option<usize>,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AmfGraph {
    pub root: AmfValue,
    pub nodes: Vec<AmfNode>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AmfDecoded {
    pub graph: AmfGraph,
    pub consumed: usize,
}
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
#[error("AMF at byte {offset}: {message}")]
pub struct AmfError {
    pub offset: usize,
    pub message: String,
}
fn fail(message: &str) -> AmfError {
    AmfError {
        offset: 0,
        message: message.into(),
    }
}
fn number(s: &str) -> Result<f64, AmfError> {
    match s {
        "NaN" => Ok(f64::NAN),
        "Infinity" => Ok(f64::INFINITY),
        "-Infinity" => Ok(f64::NEG_INFINITY),
        _ => s
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && !s.is_empty() && s.trim() == s)
            .ok_or_else(|| fail("invalid tagged number")),
    }
}
fn number_text(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v == f64::INFINITY {
        "Infinity".into()
    } else if v == f64::NEG_INFINITY {
        "-Infinity".into()
    } else if v == 0. && v.is_sign_negative() {
        "-0".into()
    } else {
        v.to_string()
    }
}
fn index(name: &str) -> Option<usize> {
    let n = name.parse::<usize>().ok()?;
    (n.to_string() == name && n < u32::MAX as usize).then_some(n)
}
#[derive(Default)]
struct Budget {
    items: usize,
    bytes: usize,
}
impl Budget {
    fn items(&mut self, n: usize) -> Result<(), AmfError> {
        self.items = self.items.saturating_add(n);
        if self.items > MAX_ITEMS {
            Err(fail("graph exceeds 100000 values/nodes/properties"))
        } else {
            Ok(())
        }
    }
    fn bytes(&mut self, n: usize) -> Result<(), AmfError> {
        self.bytes = self.bytes.saturating_add(n);
        if self.bytes > MAX_AMF_BYTES {
            Err(fail("graph strings/bytes exceed 16 MiB"))
        } else {
            Ok(())
        }
    }
}
impl AmfGraph {
    fn validate(&self) -> Result<(), AmfError> {
        let mut b = Budget::default();
        b.items(self.nodes.len())?;
        let val = |v: &AmfValue, b: &mut Budget| -> Result<(), AmfError> {
            b.items(1)?;
            match v {
                AmfValue::Number(s) => {
                    number(s)?;
                }
                AmfValue::String(s) => b.bytes(s.len())?,
                AmfValue::Ref(i) if *i >= self.nodes.len() => {
                    return Err(fail("graph reference is out of bounds"));
                }
                _ => {}
            }
            Ok(())
        };
        val(&self.root, &mut b)?;
        for node in &self.nodes {
            let entries = match node {
                AmfNode::Object {
                    class_name,
                    entries,
                } => {
                    if let Some(name) = class_name {
                        if name.is_empty() {
                            return Err(fail("class_name cannot be empty"));
                        }
                        b.bytes(name.len())?;
                    }
                    entries
                }
                AmfNode::Array {
                    dense,
                    entries,
                    amf0_length,
                } => {
                    if dense.len() > MAX_ITEMS
                        || amf0_length.is_some_and(|length| length as usize > MAX_ITEMS)
                    {
                        return Err(fail("array length exceeds budget"));
                    }
                    for v in dense {
                        val(v, &mut b)?;
                    }
                    for (key, _) in entries {
                        if key == "length"
                            || index(key).is_some_and(|i| i < dense.len() || i >= MAX_ITEMS)
                        {
                            return Err(fail(
                                "array associative index conflicts with dense data or exceeds budget",
                            ));
                        }
                    }
                    entries
                }
                AmfNode::Date { milliseconds } => {
                    number(milliseconds)?;
                    continue;
                }
                AmfNode::Xml { text } | AmfNode::XmlDocument { text } => {
                    b.bytes(text.len())?;
                    continue;
                }
                AmfNode::Bytes { base64 } => {
                    if base64.len() > MAX_AMF_BYTES.div_ceil(3) * 4 {
                        return Err(fail("ByteArray exceeds budget"));
                    }
                    let bytes = STANDARD
                        .decode(base64)
                        .map_err(|_| fail("invalid canonical base64"))?;
                    if STANDARD.encode(&bytes) != *base64 {
                        return Err(fail("invalid canonical base64"));
                    }
                    b.bytes(bytes.len())?;
                    continue;
                }
                AmfNode::VectorInt { values, .. } => {
                    if values.len() > MAX_ITEMS {
                        return Err(fail("vector length exceeds budget"));
                    }
                    b.items(values.len())?;
                    b.bytes(values.len().saturating_mul(4))?;
                    continue;
                }
                AmfNode::VectorUint { values, .. } => {
                    if values.len() > MAX_ITEMS {
                        return Err(fail("vector length exceeds budget"));
                    }
                    b.items(values.len())?;
                    b.bytes(values.len().saturating_mul(4))?;
                    continue;
                }
                AmfNode::VectorNumber { values, .. } => {
                    if values.len() > MAX_ITEMS {
                        return Err(fail("vector length exceeds budget"));
                    }
                    b.items(values.len())?;
                    b.bytes(values.len().saturating_mul(8))?;
                    for s in values {
                        number(s)?;
                    }
                    continue;
                }
                AmfNode::VectorObject {
                    type_name, values, ..
                } => {
                    if values.len() > MAX_ITEMS {
                        return Err(fail("vector length exceeds budget"));
                    }
                    b.bytes(type_name.len())?;
                    for v in values {
                        val(v, &mut b)?;
                    }
                    continue;
                }
                AmfNode::Dictionary { entries, .. } => {
                    if entries.len() > MAX_ITEMS {
                        return Err(fail("dictionary length exceeds budget"));
                    }
                    for (k, v) in entries {
                        val(k, &mut b)?;
                        val(v, &mut b)?;
                    }
                    continue;
                }
                AmfNode::Externalizable {
                    class_name, base64, ..
                } => {
                    if class_name.is_empty() {
                        return Err(fail("externalizable class_name cannot be empty"));
                    }
                    b.bytes(class_name.len())?;
                    if base64.len() > MAX_AMF_BYTES.div_ceil(3) * 4 {
                        return Err(fail("externalizable payload exceeds budget"));
                    }
                    let bytes = STANDARD
                        .decode(base64)
                        .map_err(|_| fail("invalid canonical base64"))?;
                    if STANDARD.encode(&bytes) != *base64 {
                        return Err(fail("invalid canonical base64"));
                    }
                    b.bytes(bytes.len())?;
                    continue;
                }
            };
            let mut names = HashSet::new();
            for (name, v) in entries {
                b.bytes(name.len())?;
                b.items(1)?;
                if !names.insert(name) {
                    return Err(fail("duplicate property name"));
                }
                val(v, &mut b)?;
            }
        }
        Ok(())
    }
}
pub fn amf_encode(format: u8, graph: &AmfGraph) -> Result<Vec<u8>, AmfError> {
    if !matches!(format, 0 | 3) {
        return Err(fail("objectEncoding must be 0 or 3"));
    }
    graph.validate()?;
    let mut w = Writer {
        out: vec![],
        graph,
        refs0: HashMap::new(),
        sol_amf0_slots: None,
        refs3: HashMap::new(),
        strings: HashMap::new(),
        traits: HashMap::new(),
    };
    w.value(&graph.root, format, 0)?;
    Ok(w.out)
}
struct Writer<'a> {
    out: Vec<u8>,
    graph: &'a AmfGraph,
    refs0: HashMap<usize, usize>,
    // Native AMF0 SOL streams number every inline value, including primitives.
    // Ordinary AMF0 values retain the specification's object-only table.
    sol_amf0_slots: Option<usize>,
    refs3: HashMap<usize, usize>,
    strings: HashMap<String, usize>,
    traits: HashMap<(bool, String), usize>,
}
impl Writer<'_> {
    fn put(&mut self, v: &[u8]) -> Result<(), AmfError> {
        if self.out.len().saturating_add(v.len()) > MAX_AMF_BYTES {
            return Err(fail("encoded value exceeds 16 MiB"));
        }
        self.out.extend_from_slice(v);
        Ok(())
    }
    fn byte(&mut self, v: u8) -> Result<(), AmfError> {
        self.put(&[v])
    }
    fn u29(&mut self, n: u32) -> Result<(), AmfError> {
        if n < 0x80 {
            self.byte(n as u8)
        } else if n < 0x4000 {
            self.put(&[((n >> 7) as u8) | 0x80, (n & 0x7f) as u8])
        } else if n < 0x20_0000 {
            self.put(&[
                ((n >> 14) as u8) | 0x80,
                ((n >> 7) as u8) | 0x80,
                (n & 0x7f) as u8,
            ])
        } else {
            self.put(&[
                ((n >> 22) as u8) | 0x80,
                ((n >> 15) as u8) | 0x80,
                ((n >> 8) as u8) | 0x80,
                n as u8,
            ])
        }
    }
    fn string3(&mut self, s: &str) -> Result<(), AmfError> {
        if s.is_empty() {
            return self.byte(1);
        }
        if let Some(i) = self.strings.get(s) {
            return self.u29((*i as u32) << 1);
        }
        self.u29(((s.len() as u32) << 1) | 1)?;
        self.put(s.as_bytes())?;
        self.strings.insert(s.into(), self.strings.len());
        Ok(())
    }
    fn name0(&mut self, s: &str) -> Result<(), AmfError> {
        let n = u16::try_from(s.len())
            .map_err(|_| fail("AMF0 property names are limited to 65535 UTF-8 bytes"))?;
        self.put(&n.to_be_bytes())?;
        self.put(s.as_bytes())
    }
    fn value(&mut self, v: &AmfValue, format: u8, depth: usize) -> Result<(), AmfError> {
        if depth > MAX_DEPTH {
            return Err(fail("value nesting exceeds 128"));
        }
        if format == 0 {
            let reference = matches!(v, AmfValue::Ref(id) if self.refs0.contains_key(id));
            if !reference && let Some(slots) = &mut self.sol_amf0_slots {
                *slots += 1;
            }
        }
        match v {
            AmfValue::Undefined => self.byte(if format == 0 { 6 } else { 0 }),
            AmfValue::Null => self.byte(if format == 0 { 5 } else { 1 }),
            AmfValue::Bool(v) => {
                if format == 0 {
                    self.put(&[1, u8::from(*v)])
                } else {
                    self.byte(if *v { 3 } else { 2 })
                }
            }
            AmfValue::Number(s) => {
                let n = number(s)?;
                if format == 3 && n.fract() == 0. && !n.is_sign_negative() && n <= 268_435_455.
                    || format == 3 && n.fract() == 0. && (-268_435_456. ..0.).contains(&n)
                {
                    self.byte(4)?;
                    self.u29((n as i32 as u32) & 0x1fff_ffff)
                } else {
                    self.byte(if format == 0 { 0 } else { 5 })?;
                    self.put(&n.to_be_bytes())
                }
            }
            AmfValue::String(s) => {
                if format == 3 {
                    self.byte(6)?;
                    self.string3(s)
                } else {
                    if s.len() <= u16::MAX as usize {
                        self.byte(2)?;
                        self.name0(s)
                    } else {
                        self.byte(12)?;
                        self.put(&(s.len() as u32).to_be_bytes())?;
                        self.put(s.as_bytes())
                    }
                }
            }
            AmfValue::Ref(id) => self.node(*id, format, depth),
        }
    }
    fn node(&mut self, id: usize, format: u8, depth: usize) -> Result<(), AmfError> {
        let node = &self.graph.nodes[id];
        if format == 0 {
            // Types introduced with AVM+ retain their type through the standard
            // AMF0 switch marker rather than masquerading as legacy XMLDocument.
            if matches!(
                node,
                AmfNode::Bytes { .. }
                    | AmfNode::Xml { .. }
                    | AmfNode::VectorInt { .. }
                    | AmfNode::VectorUint { .. }
                    | AmfNode::VectorNumber { .. }
                    | AmfNode::VectorObject { .. }
                    | AmfNode::Dictionary { .. }
                    | AmfNode::Externalizable { .. }
            ) {
                self.byte(17)?;
                return self.node(id, 3, depth);
            }
            if let AmfNode::XmlDocument { text } = node {
                self.byte(15)?;
                self.put(&(text.len() as u32).to_be_bytes())?;
                return self.put(text.as_bytes());
            }
            if let AmfNode::Date { milliseconds } = node {
                self.byte(11)?;
                self.put(&number(milliseconds)?.to_be_bytes())?;
                return self.put(&[0, 0]);
            }
            if let Some(i) = self.refs0.get(&id) {
                let i =
                    u16::try_from(*i).map_err(|_| fail("AMF0 reference index exceeds 65535"))?;
                self.byte(7)?;
                return self.put(&i.to_be_bytes());
            }
            let reference = self
                .sol_amf0_slots
                .map_or(self.refs0.len(), |slots| slots - 1);
            if reference > u16::MAX as usize {
                return Err(fail("AMF0 reference index exceeds 65535"));
            }
            self.refs0.insert(id, reference);
            match node {
                AmfNode::Object {
                    class_name,
                    entries,
                } => {
                    if let Some(class) = class_name {
                        self.byte(16)?;
                        self.name0(class)?;
                    } else {
                        self.byte(3)?;
                    }
                    self.entries0(entries, depth)?;
                    self.put(&[0, 0, 9])
                }
                AmfNode::Array {
                    dense,
                    entries,
                    amf0_length,
                } => {
                    let associative = !entries.is_empty() || amf0_length.is_some();
                    let length = amf0_length.unwrap_or_else(|| {
                        entries
                            .iter()
                            .filter_map(|(name, _)| index(name).map(|i| i + 1))
                            .fold(dense.len(), usize::max) as u32
                    });
                    self.byte(if associative { 8 } else { 10 })?;
                    self.put(&length.to_be_bytes())?;
                    for (i, v) in dense.iter().enumerate() {
                        if associative {
                            self.name0(&i.to_string())?;
                        }
                        self.value(v, 0, depth + 1)?;
                    }
                    if associative {
                        self.entries0(entries, depth)?;
                        self.put(&[0, 0, 9])?;
                    }
                    Ok(())
                }
                _ => unreachable!(),
            }
        } else {
            let marker = match node {
                AmfNode::Object { .. } | AmfNode::Externalizable { .. } => 10,
                AmfNode::Array { .. } => 9,
                AmfNode::Date { .. } => 8,
                AmfNode::Bytes { .. } => 12,
                AmfNode::XmlDocument { .. } => 7,
                AmfNode::Xml { .. } => 11,
                AmfNode::VectorInt { .. } => 13,
                AmfNode::VectorUint { .. } => 14,
                AmfNode::VectorNumber { .. } => 15,
                AmfNode::VectorObject { .. } => 16,
                AmfNode::Dictionary { .. } => 17,
            };
            self.byte(marker)?;
            if let Some(i) = self.refs3.get(&id) {
                return self.u29((*i as u32) << 1);
            }
            self.refs3.insert(id, self.refs3.len());
            match node {
                AmfNode::Object {
                    class_name,
                    entries,
                } => {
                    let class = class_name.as_deref().unwrap_or("");
                    let key = (false, class.to_owned());
                    if let Some(&trait_index) = self.traits.get(&key) {
                        self.u29(((trait_index as u32) << 2) | 1)?;
                    } else {
                        let next = self.traits.len();
                        self.traits.insert(key, next);
                        self.u29(11)?;
                        self.string3(class)?;
                    }
                    self.entries3(entries, depth)?;
                    self.string3("")
                }
                AmfNode::Externalizable {
                    class_name, base64, ..
                } => {
                    let key = (true, class_name.clone());
                    if let Some(&trait_index) = self.traits.get(&key) {
                        self.u29(((trait_index as u32) << 2) | 1)?;
                    } else {
                        let next = self.traits.len();
                        self.traits.insert(key, next);
                        self.u29(7)?;
                        self.string3(class_name)?;
                    }
                    let bytes = STANDARD
                        .decode(base64)
                        .map_err(|_| fail("invalid base64"))?;
                    self.put(&bytes)
                }
                AmfNode::Array { dense, entries, .. } => {
                    self.u29(((dense.len() as u32) << 1) | 1)?;
                    self.entries3(entries, depth)?;
                    self.string3("")?;
                    for v in dense {
                        self.value(v, 3, depth + 1)?;
                    }
                    Ok(())
                }
                AmfNode::Date { milliseconds } => {
                    self.byte(1)?;
                    self.put(&number(milliseconds)?.to_be_bytes())
                }
                AmfNode::Bytes { base64 } => {
                    let bytes = STANDARD
                        .decode(base64)
                        .map_err(|_| fail("invalid base64"))?;
                    self.u29(((bytes.len() as u32) << 1) | 1)?;
                    self.put(&bytes)
                }
                AmfNode::Xml { text } | AmfNode::XmlDocument { text } => {
                    self.u29(((text.len() as u32) << 1) | 1)?;
                    self.put(text.as_bytes())
                }
                AmfNode::VectorInt { fixed, values } => {
                    self.u29(((values.len() as u32) << 1) | 1)?;
                    self.byte(u8::from(*fixed))?;
                    for v in values {
                        self.put(&v.to_be_bytes())?;
                    }
                    Ok(())
                }
                AmfNode::VectorUint { fixed, values } => {
                    self.u29(((values.len() as u32) << 1) | 1)?;
                    self.byte(u8::from(*fixed))?;
                    for v in values {
                        self.put(&v.to_be_bytes())?;
                    }
                    Ok(())
                }
                AmfNode::VectorNumber { fixed, values } => {
                    self.u29(((values.len() as u32) << 1) | 1)?;
                    self.byte(u8::from(*fixed))?;
                    for s in values {
                        self.put(&number(s)?.to_be_bytes())?;
                    }
                    Ok(())
                }
                AmfNode::VectorObject {
                    fixed,
                    type_name,
                    values,
                } => {
                    self.u29(((values.len() as u32) << 1) | 1)?;
                    self.byte(u8::from(*fixed))?;
                    self.string3(type_name)?;
                    for v in values {
                        self.value(v, 3, depth + 1)?;
                    }
                    Ok(())
                }
                AmfNode::Dictionary { weak_keys, entries } => {
                    self.u29(((entries.len() as u32) << 1) | 1)?;
                    self.byte(u8::from(*weak_keys))?;
                    for (k, v) in entries {
                        self.value(k, 3, depth + 1)?;
                        self.value(v, 3, depth + 1)?;
                    }
                    Ok(())
                }
            }
        }
    }
    fn entries0(&mut self, entries: &[(String, AmfValue)], depth: usize) -> Result<(), AmfError> {
        for (name, v) in entries {
            self.name0(name)?;
            self.value(v, 0, depth + 1)?;
        }
        Ok(())
    }
    fn entries3(&mut self, entries: &[(String, AmfValue)], depth: usize) -> Result<(), AmfError> {
        for (name, v) in entries {
            if name.is_empty() {
                return Err(fail(
                    "empty AMF3 dynamic member names are not representable",
                ));
            }
            self.string3(name)?;
            self.value(v, 3, depth + 1)?;
        }
        Ok(())
    }
}

pub type ExternalizableReader<'a> =
    &'a mut dyn FnMut(&str, &[u8]) -> Result<(usize, Option<usize>), String>;

/// Zero-copy `IExternalizable` stream callback (`RT-14`) receiving `(class_name, byte_offset)`
/// relative to the start of the `bytes` buffer passed to [`AmfDecoded::decode_with_ext_offset`]
/// or [`AmfDecoded::decode_sol_with_ext_offset`].
pub type ExternalizableOffsetReader<'a> =
    &'a mut dyn FnMut(&str, usize) -> Result<(usize, Option<usize>), String>;

enum ExtReaderCallback<'b> {
    Slice(ExternalizableReader<'b>),
    Offset(ExternalizableOffsetReader<'b>),
}

#[derive(Clone)]
struct Trait {
    class_name: Option<String>,
    dynamic: bool,
    externalizable: bool,
    names: Vec<String>,
}
struct Reader<'a, 'b> {
    data: &'a [u8],
    pos: usize,
    nodes: Vec<AmfNode>,
    refs0: Vec<Option<usize>>,
    sol_amf0_slots: bool,
    refs3: Vec<usize>,
    strings: Vec<String>,
    traits: Vec<Trait>,
    budget: Budget,
    ext_reader: Option<ExtReaderCallback<'b>>,
}
pub fn amf_decode(format: u8, bytes: &[u8]) -> Result<AmfDecoded, AmfError> {
    AmfDecoded::decode_with_ext(format, bytes, None)
}
impl AmfDecoded {
    pub fn decode_with_ext(
        format: u8,
        bytes: &[u8],
        ext_reader: Option<ExternalizableReader<'_>>,
    ) -> Result<AmfDecoded, AmfError> {
        Self::decode_inner(format, bytes, ext_reader.map(ExtReaderCallback::Slice))
    }

    /// Decode an AMF0/AMF3 stream using a zero-copy `(class_name, byte_offset)` callback (`RT-14`).
    pub fn decode_with_ext_offset(
        format: u8,
        bytes: &[u8],
        ext_reader: Option<ExternalizableOffsetReader<'_>>,
    ) -> Result<AmfDecoded, AmfError> {
        Self::decode_inner(format, bytes, ext_reader.map(ExtReaderCallback::Offset))
    }

    fn decode_inner(
        format: u8,
        bytes: &[u8],
        ext_reader: Option<ExtReaderCallback<'_>>,
    ) -> Result<AmfDecoded, AmfError> {
        if !matches!(format, 0 | 3) {
            return Err(fail("objectEncoding must be 0 or 3"));
        }
        let mut r = Reader {
            data: bytes,
            pos: 0,
            nodes: vec![],
            refs0: vec![],
            sol_amf0_slots: false,
            refs3: vec![],
            strings: vec![],
            traits: vec![],
            budget: Budget::default(),
            ext_reader,
        };
        let root = r.value(format, 0).map_err(|mut error| {
            error.offset = r.pos;
            error
        })?;
        Ok(AmfDecoded {
            graph: AmfGraph {
                root,
                nodes: r.nodes,
            },
            consumed: r.pos,
        })
    }
}
impl Reader<'_, '_> {
    fn take(&mut self, n: usize) -> Result<&[u8], AmfError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| fail("byte length overflow"))?;
        if end > MAX_AMF_BYTES {
            return Err(fail("encoded value exceeds 16 MiB"));
        }
        let result = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| fail("truncated AMF value"))?;
        self.pos = end;
        Ok(result)
    }
    fn byte(&mut self) -> Result<u8, AmfError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, AmfError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, AmfError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn double(&mut self) -> Result<String, AmfError> {
        Ok(number_text(f64::from_be_bytes(
            self.take(8)?.try_into().unwrap(),
        )))
    }
    fn u29(&mut self) -> Result<u32, AmfError> {
        let mut n = 0;
        for _ in 0..3 {
            let b = self.byte()?;
            n = (n << 7) | u32::from(b & 127);
            if b < 128 {
                return Ok(n);
            }
        }
        Ok((n << 8) | u32::from(self.byte()?))
    }
    fn text(&mut self, n: usize) -> Result<String, AmfError> {
        self.budget.bytes(n)?;
        let s = std::str::from_utf8(self.take(n)?).map_err(|_| fail("invalid UTF-8"))?;
        Ok(s.into())
    }
    fn string3(&mut self) -> Result<String, AmfError> {
        let h = self.u29()?;
        if h & 1 == 0 {
            let s = self
                .strings
                .get((h >> 1) as usize)
                .ok_or_else(|| fail("invalid AMF3 string reference"))?;
            self.budget.bytes(s.len())?;
            Ok(s.clone())
        } else {
            let s = self.text((h >> 1) as usize)?;
            if !s.is_empty() {
                self.budget.items(1)?;
                self.strings.push(s.clone());
            }
            Ok(s)
        }
    }
    fn node(&mut self, format: u8, reserved0: Option<usize>) -> Result<usize, AmfError> {
        self.budget.items(1)?;
        let id = self.nodes.len();
        self.nodes.push(AmfNode::Object {
            class_name: None,
            entries: vec![],
        });
        if format == 0 {
            if let Some(slot) = reserved0 {
                self.refs0[slot] = Some(id);
            } else {
                self.refs0.push(Some(id));
            }
        } else {
            self.refs3.push(id);
        }
        Ok(id)
    }
    fn count(&self, n: usize) -> Result<(), AmfError> {
        if n > MAX_ITEMS.saturating_sub(self.budget.items) {
            Err(fail("declared collection count exceeds budget"))
        } else {
            Ok(())
        }
    }
    fn value(&mut self, format: u8, depth: usize) -> Result<AmfValue, AmfError> {
        if depth > MAX_DEPTH {
            return Err(fail("value nesting exceeds 128"));
        }
        self.budget.items(1)?;
        let marker = self.byte()?;
        if format == 0 {
            // SOL's scalar slots affect numbering but are never legal object
            // reference targets. A reference reuses a slot rather than adding one.
            let reserved0 = if self.sol_amf0_slots && marker != 7 {
                let slot = self.refs0.len();
                self.refs0.push(None);
                Some(slot)
            } else {
                None
            };
            match marker {
                0 => Ok(AmfValue::Number(self.double()?)),
                1 => Ok(AmfValue::Bool(self.byte()? != 0)),
                2 => {
                    let n = self.u16()? as usize;
                    Ok(AmfValue::String(self.text(n)?))
                }
                5 => Ok(AmfValue::Null),
                6 => Ok(AmfValue::Undefined),
                7 => {
                    let i = self.u16()? as usize;
                    Ok(AmfValue::Ref(
                        self.refs0
                            .get(i)
                            .copied()
                            .flatten()
                            .ok_or_else(|| fail("invalid AMF0 object reference"))?,
                    ))
                }
                3 | 8 | 10 | 16 => {
                    let id = self.node(0, reserved0)?;
                    let node = if marker == 10 {
                        let count = self.u32()? as usize;
                        self.count(count)?;
                        let mut dense = Vec::with_capacity(count);
                        for _ in 0..count {
                            dense.push(self.value(0, depth + 1)?);
                        }
                        AmfNode::Array {
                            dense,
                            entries: vec![],
                            amf0_length: None,
                        }
                    } else if marker == 16 {
                        let n = self.u16()? as usize;
                        let class = self.text(n)?;
                        let entries = self.entries0(depth)?;
                        AmfNode::Object {
                            class_name: (!class.is_empty()).then_some(class),
                            entries,
                        }
                    } else {
                        let amf0_length = if marker == 8 {
                            let length = self.u32()?;
                            if length as usize > MAX_ITEMS {
                                return Err(fail("AMF0 array length hint exceeds budget"));
                            }
                            Some(length)
                        } else {
                            None
                        };
                        let entries = self.entries0(depth)?;
                        if marker == 8 {
                            self.array(vec![], entries, amf0_length)?
                        } else {
                            AmfNode::Object {
                                class_name: None,
                                entries,
                            }
                        }
                    };
                    self.nodes[id] = node;
                    Ok(AmfValue::Ref(id))
                }
                11 => {
                    let milliseconds = self.double()?;
                    self.take(2)?;
                    self.budget.items(1)?;
                    let id = self.nodes.len();
                    self.nodes.push(AmfNode::Date { milliseconds });
                    Ok(AmfValue::Ref(id))
                }
                12 => {
                    let n = self.u32()? as usize;
                    Ok(AmfValue::String(self.text(n)?))
                }
                15 => {
                    let n = self.u32()? as usize;
                    let text = self.text(n)?;
                    self.budget.items(1)?;
                    let id = self.nodes.len();
                    // AMF0 XMLDocument, like Date, is inline and does not enter
                    // the standard AMF0 complex-object reference table.
                    self.nodes.push(AmfNode::XmlDocument { text });
                    Ok(AmfValue::Ref(id))
                }
                17 => self.value(3, depth + 1),
                _ => Err(fail(
                    "unsupported AMF0 marker (MovieClip/RecordSet/legacy extensions are unsupported)",
                )),
            }
        } else {
            match marker {
                0 => Ok(AmfValue::Undefined),
                1 => Ok(AmfValue::Null),
                2 => Ok(AmfValue::Bool(false)),
                3 => Ok(AmfValue::Bool(true)),
                4 => {
                    let n = self.u29()?;
                    let signed = if n & 0x1000_0000 != 0 {
                        (n | 0xe000_0000) as i32
                    } else {
                        n as i32
                    };
                    Ok(AmfValue::Number(signed.to_string()))
                }
                5 => Ok(AmfValue::Number(self.double()?)),
                6 => Ok(AmfValue::String(self.string3()?)),
                7..=17 => self.complex3(marker, depth),
                _ => Err(fail("unsupported AMF3 marker")),
            }
        }
    }
    fn entries0(&mut self, depth: usize) -> Result<Vec<(String, AmfValue)>, AmfError> {
        let mut result = vec![];
        let mut names = HashSet::new();
        loop {
            let n = self.u16()? as usize;
            if n == 0 && self.data.get(self.pos) == Some(&9) {
                self.byte()?;
                break;
            }
            self.budget.items(1)?;
            let name = self.text(n)?;
            if !names.insert(name.clone()) {
                return Err(fail("duplicate member name"));
            }
            let v = self.value(0, depth + 1)?;
            result.push((name, v));
        }
        Ok(result)
    }
    fn entries3(
        &mut self,
        depth: usize,
        names: &mut HashSet<String>,
    ) -> Result<Vec<(String, AmfValue)>, AmfError> {
        let mut result = vec![];
        loop {
            let name = self.string3()?;
            if name.is_empty() {
                break;
            }
            self.budget.items(1)?;
            if !names.insert(name.clone()) {
                return Err(fail("duplicate member name"));
            }
            let v = self.value(3, depth + 1)?;
            result.push((name, v));
        }
        Ok(result)
    }
    fn array(
        &self,
        dense: Vec<AmfValue>,
        entries: Vec<(String, AmfValue)>,
        amf0_length: Option<u32>,
    ) -> Result<AmfNode, AmfError> {
        for (name, _) in &entries {
            if name == "length" {
                return Err(fail("associative length member is not supported"));
            }
            if let Some(i) = index(name)
                && (i < dense.len() || i >= MAX_ITEMS)
            {
                return Err(fail(
                    "associative index conflicts with dense data or exceeds budget",
                ));
            }
        }
        // Numeric associative keys are actual properties; absent indices stay
        // absent. Expanding to Undefined would change enumeration and ownership.
        Ok(AmfNode::Array {
            dense,
            entries,
            amf0_length,
        })
    }
    fn complex3(&mut self, marker: u8, depth: usize) -> Result<AmfValue, AmfError> {
        let h = self.u29()?;
        if h & 1 == 0 {
            let id = *self
                .refs3
                .get((h >> 1) as usize)
                .ok_or_else(|| fail("invalid AMF3 object reference"))?;
            let valid = matches!(
                (&self.nodes[id], marker),
                (AmfNode::Date { .. }, 8)
                    | (AmfNode::Array { .. }, 9)
                    | (AmfNode::Object { .. } | AmfNode::Externalizable { .. }, 10)
                    | (AmfNode::Bytes { .. }, 12)
                    | (AmfNode::XmlDocument { .. }, 7)
                    | (AmfNode::Xml { .. }, 11)
                    | (AmfNode::VectorInt { .. }, 13)
                    | (AmfNode::VectorUint { .. }, 14)
                    | (AmfNode::VectorNumber { .. }, 15)
                    | (AmfNode::VectorObject { .. }, 16)
                    | (AmfNode::Dictionary { .. }, 17)
            );
            if !valid {
                return Err(fail("AMF3 reference marker/type mismatch"));
            }
            return Ok(AmfValue::Ref(id));
        }
        let id = self.node(3, None)?;
        match marker {
            7 | 8 | 11 | 12 | 13 | 14 | 15 => self.complex3_leaf(id, marker, h)?,
            9 => self.complex3_array(id, h, depth)?,
            10 => self.complex3_object(id, h, depth)?,
            16 => self.complex3_vector_object(id, h, depth)?,
            17 => self.complex3_dictionary(id, h, depth)?,
            _ => unreachable!(),
        }
        Ok(AmfValue::Ref(id))
    }
    #[inline(never)]
    fn complex3_leaf(&mut self, id: usize, marker: u8, h: u32) -> Result<(), AmfError> {
        let node = match marker {
            7 | 11 => {
                let text = self.text((h >> 1) as usize)?;
                if marker == 7 {
                    AmfNode::XmlDocument { text }
                } else {
                    AmfNode::Xml { text }
                }
            }
            8 => AmfNode::Date {
                milliseconds: self.double()?,
            },
            12 => {
                let n = (h >> 1) as usize;
                self.budget.bytes(n)?;
                AmfNode::Bytes {
                    base64: STANDARD.encode(self.take(n)?),
                }
            }
            13 => {
                let n = (h >> 1) as usize;
                self.count(n)?;
                self.budget.items(n)?;
                self.budget.bytes(n.saturating_mul(4))?;
                let fixed = self.byte()? != 0;
                let mut values = Vec::with_capacity(n);
                for _ in 0..n {
                    values.push(i32::from_be_bytes(self.take(4)?.try_into().unwrap()));
                }
                AmfNode::VectorInt { fixed, values }
            }
            14 => {
                let n = (h >> 1) as usize;
                self.count(n)?;
                self.budget.items(n)?;
                self.budget.bytes(n.saturating_mul(4))?;
                let fixed = self.byte()? != 0;
                let mut values = Vec::with_capacity(n);
                for _ in 0..n {
                    values.push(self.u32()?);
                }
                AmfNode::VectorUint { fixed, values }
            }
            15 => {
                let n = (h >> 1) as usize;
                self.count(n)?;
                self.budget.items(n)?;
                self.budget.bytes(n.saturating_mul(8))?;
                let fixed = self.byte()? != 0;
                let mut values = Vec::with_capacity(n);
                for _ in 0..n {
                    values.push(self.double()?);
                }
                AmfNode::VectorNumber { fixed, values }
            }
            _ => unreachable!(),
        };
        self.nodes[id] = node;
        Ok(())
    }
    fn complex3_array(&mut self, id: usize, h: u32, depth: usize) -> Result<(), AmfError> {
        let n = (h >> 1) as usize;
        self.count(n)?;
        self.nodes[id] = AmfNode::Array {
            dense: vec![],
            entries: vec![],
            amf0_length: None,
        };
        let entries = self.entries3(depth, &mut HashSet::new())?;
        self.count(n)?;
        let mut dense = Vec::with_capacity(n);
        for _ in 0..n {
            dense.push(self.value(3, depth + 1)?);
        }
        self.nodes[id] = self.array(dense, entries, None)?;
        Ok(())
    }
    #[inline(never)]
    fn decode_object_traits(&mut self, h: u32) -> Result<Trait, AmfError> {
        if h & 2 == 0 {
            self.traits
                .get((h >> 2) as usize)
                .ok_or_else(|| fail("invalid AMF3 trait reference"))
                .cloned()
        } else if h & 4 != 0 {
            if (h >> 3) != 0 {
                return Err(fail("invalid AMF3 externalizable trait header"));
            }
            let class = self.string3()?;
            if class.is_empty() {
                return Err(fail(
                    "externalizable object requires a non-empty class alias",
                ));
            }
            let t = Trait {
                class_name: Some(class),
                dynamic: false,
                externalizable: true,
                names: vec![],
            };
            self.traits.push(t.clone());
            Ok(t)
        } else {
            let count = (h >> 4) as usize;
            self.count(count)?;
            let class = self.string3()?;
            let mut names = Vec::with_capacity(count);
            let mut seen = HashSet::new();
            for _ in 0..count {
                self.budget.items(1)?;
                let name = self.string3()?;
                if !seen.insert(name.clone()) {
                    return Err(fail("duplicate sealed member name"));
                }
                names.push(name);
            }
            let t = Trait {
                class_name: (!class.is_empty()).then_some(class),
                dynamic: h & 8 != 0,
                externalizable: false,
                names,
            };
            self.traits.push(t.clone());
            Ok(t)
        }
    }
    #[inline(never)]
    fn decode_externalizable_body(
        &mut self,
        id: usize,
        class_name: String,
    ) -> Result<(), AmfError> {
        self.nodes[id] = AmfNode::Externalizable {
            class_name: class_name.clone(),
            base64: String::new(),
            ext_token: None,
        };
        if self.pos > self.data.len() {
            return Err(fail("truncated AMF value"));
        }
        let avail = self.data.len() - self.pos;
        let offset = self.pos;
        let data = self.data;
        let reader = self
            .ext_reader
            .as_mut()
            .ok_or_else(|| fail("externalizable objects require an externalizable class reader"))?;
        let cb_res = match reader {
            ExtReaderCallback::Slice(cb) => cb(&class_name, &data[offset..]),
            ExtReaderCallback::Offset(cb) => cb(&class_name, offset),
        };
        let (consumed, ext_token) = cb_res.map_err(|msg| {
            fail(if msg.is_empty() {
                "externalizable readExternal failed"
            } else {
                &msg
            })
        })?;
        if consumed > avail {
            return Err(fail("externalizable reader consumed past remaining stream"));
        }
        self.budget.bytes(consumed)?;
        let raw = self.take(consumed)?;
        self.nodes[id] = AmfNode::Externalizable {
            class_name,
            base64: STANDARD.encode(raw),
            ext_token,
        };
        Ok(())
    }
    fn complex3_object(&mut self, id: usize, h: u32, depth: usize) -> Result<(), AmfError> {
        let traits = self.decode_object_traits(h)?;
        if traits.externalizable {
            let class_name = traits
                .class_name
                .ok_or_else(|| fail("externalizable object requires a class alias"))?;
            return self.decode_externalizable_body(id, class_name);
        }
        let mut entries = vec![];
        let mut seen = HashSet::new();
        for name in traits.names {
            self.budget.items(1)?;
            self.budget.bytes(name.len())?;
            seen.insert(name.clone());
            entries.push((name, self.value(3, depth + 1)?));
        }
        if traits.dynamic {
            entries.extend(self.entries3(depth, &mut seen)?);
        }
        self.nodes[id] = AmfNode::Object {
            class_name: traits.class_name,
            entries,
        };
        Ok(())
    }
    fn complex3_vector_object(&mut self, id: usize, h: u32, depth: usize) -> Result<(), AmfError> {
        let n = (h >> 1) as usize;
        self.count(n)?;
        let fixed = self.byte()? != 0;
        self.nodes[id] = AmfNode::VectorObject {
            fixed,
            type_name: String::new(),
            values: vec![],
        };
        let type_name = self.string3()?;
        let mut values = Vec::with_capacity(n);
        for _ in 0..n {
            values.push(self.value(3, depth + 1)?);
        }
        self.nodes[id] = AmfNode::VectorObject {
            fixed,
            type_name,
            values,
        };
        Ok(())
    }
    fn complex3_dictionary(&mut self, id: usize, h: u32, depth: usize) -> Result<(), AmfError> {
        let n = (h >> 1) as usize;
        self.count(n.saturating_mul(2))?;
        let weak_keys = self.byte()? != 0;
        self.nodes[id] = AmfNode::Dictionary {
            weak_keys,
            entries: vec![],
        };
        let mut entries = Vec::with_capacity(n);
        for _ in 0..n {
            let k = self.value(3, depth + 1)?;
            let v = self.value(3, depth + 1)?;
            entries.push((k, v));
        }
        self.nodes[id] = AmfNode::Dictionary { weak_keys, entries };
        Ok(())
    }
}

fn validate_sol_name(name: &str) -> Result<(), AmfError> {
    // Match the host SharedObject name policy. Names are logical identifiers,
    // not filesystem paths; valid hierarchical names retain their slashes.
    let invalid_character = |c: char| {
        c <= '\u{1f}'
            || c == '\u{7f}'
            || " ~%&\\;:\"',<>?#".contains(c)
            || matches!(
                c,
                '\u{a0}' | '\u{1680}' | '\u{2000}'
                    ..='\u{200a}'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{202f}'
                        | '\u{205f}'
                        | '\u{3000}'
                        | '\u{feff}'
            )
    };
    if name.is_empty()
        || name.encode_utf16().count() > 1024
        || name.chars().any(invalid_character)
        || name.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(fail(
            "SOL name requires 1–1024 UTF-16 units without whitespace, control characters, empty/dot path components or ~%&\\;:\"',<>?#",
        ));
    }
    Ok(())
}

impl AmfGraph {
    /// Encode this object graph as a Flash Local Shared Object (`.sol` / `TCSO`) binary container.
    pub fn encode_sol(&self, name: &str, format: u8) -> Result<Vec<u8>, AmfError> {
        if !matches!(format, 0 | 3) {
            return Err(fail("objectEncoding must be 0 or 3"));
        }
        validate_sol_name(name)?;
        let name_len =
            u16::try_from(name.len()).map_err(|_| fail("SOL name exceeds 65535 UTF-8 bytes"))?;
        self.validate()?;

        let entries: &[(String, AmfValue)] = match &self.root {
            AmfValue::Null | AmfValue::Undefined => &[],
            AmfValue::Ref(root_id) => match self.nodes.get(*root_id) {
                Some(AmfNode::Object { entries, .. }) => entries.as_slice(),
                _ => return Err(fail("SOL root must be an Object node")),
            },
            _ => return Err(fail("SOL root must be an Object node")),
        };

        let mut w = Writer {
            out: vec![],
            graph: self,
            refs0: HashMap::new(),
            sol_amf0_slots: (format == 0).then_some(0),
            refs3: HashMap::new(),
            strings: HashMap::new(),
            traits: HashMap::new(),
        };
        for (prop_name, prop_val) in entries {
            if prop_name.is_empty() {
                return Err(fail("SOL property name cannot be empty"));
            }
            if format == 0 {
                w.name0(prop_name)?;
                w.value(prop_val, 0, 1)?;
                w.byte(0)?;
            } else {
                w.string3(prop_name)?;
                w.value(prop_val, 3, 1)?;
                w.byte(0)?;
            }
        }

        let body_len = 4usize
            .saturating_add(6)
            .saturating_add(2)
            .saturating_add(name.len())
            .saturating_add(4)
            .saturating_add(w.out.len());
        if body_len.saturating_add(6) > MAX_AMF_BYTES {
            return Err(fail("SOL container exceeds 16 MiB including its header"));
        }
        let body_len_u32 =
            u32::try_from(body_len).map_err(|_| fail("SOL container exceeds 4 GiB"))?;

        let mut out = Vec::with_capacity(6 + body_len);
        out.extend_from_slice(&[0x00, 0xBF]);
        out.extend_from_slice(&body_len_u32.to_be_bytes());
        out.extend_from_slice(b"TCSO");
        out.extend_from_slice(&[0x00, 0x04, 0x00, 0x00, 0x00, 0x00]);
        out.extend_from_slice(&name_len.to_be_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&u32::from(format).to_be_bytes());
        out.extend_from_slice(&w.out);
        Ok(out)
    }
}

impl AmfDecoded {
    /// Decode a Flash Local Shared Object (`.sol` / `TCSO`) binary container into `(name, format, decoded)`.
    pub fn decode_sol(bytes: &[u8]) -> Result<(String, u8, AmfDecoded), AmfError> {
        Self::decode_sol_with_ext(bytes, None)
    }

    pub fn decode_sol_with_ext(
        bytes: &[u8],
        ext_reader: Option<ExternalizableReader<'_>>,
    ) -> Result<(String, u8, AmfDecoded), AmfError> {
        Self::decode_sol_inner(bytes, ext_reader.map(ExtReaderCallback::Slice))
    }

    /// Decode a Flash Local Shared Object (`.sol` / `TCSO`) container using a zero-copy
    /// `(class_name, byte_offset)` callback (`RT-14`).
    pub fn decode_sol_with_ext_offset(
        bytes: &[u8],
        ext_reader: Option<ExternalizableOffsetReader<'_>>,
    ) -> Result<(String, u8, AmfDecoded), AmfError> {
        Self::decode_sol_inner(bytes, ext_reader.map(ExtReaderCallback::Offset))
    }

    fn decode_sol_inner(
        bytes: &[u8],
        ext_reader: Option<ExtReaderCallback<'_>>,
    ) -> Result<(String, u8, AmfDecoded), AmfError> {
        if bytes.len() > MAX_AMF_BYTES {
            return Err(fail("SOL container exceeds 16 MiB including its header"));
        }
        if bytes.len() < 18 {
            return Err(fail("truncated SOL header"));
        }
        if bytes[0..2] != [0x00, 0xBF] || &bytes[6..10] != b"TCSO" {
            return Err(fail("invalid SOL magic header (expected 0x00BF ... TCSO)"));
        }
        if bytes[10..16] != [0x00, 0x04, 0x00, 0x00, 0x00, 0x00] {
            return Err(fail("unsupported SOL version header"));
        }
        let declared_body = u32::from_be_bytes(bytes[2..6].try_into().unwrap()) as usize;
        let end = 6usize
            .checked_add(declared_body)
            .ok_or_else(|| fail("SOL length overflow"))?;
        if end > bytes.len() {
            return Err(fail("truncated SOL body"));
        }
        if end < bytes.len() {
            return Err(fail(
                "SOL container contains trailing bytes after its declared length",
            ));
        }
        let slice = &bytes[..end];
        let mut r = Reader {
            data: slice,
            pos: 16,
            nodes: vec![],
            refs0: vec![],
            sol_amf0_slots: true,
            refs3: vec![],
            strings: vec![],
            traits: vec![],
            budget: Budget::default(),
            ext_reader,
        };
        let result = (|| -> Result<(String, u8, usize), AmfError> {
            let name_len = r.u16()? as usize;
            let name = r.text(name_len)?;
            validate_sol_name(&name)?;
            let format_u32 = r.u32()?;
            let format = match format_u32 {
                0 => 0u8,
                3 => 3u8,
                _ => return Err(fail("SOL objectEncoding must be 0 or 3")),
            };
            r.budget.items(1)?;
            let root_id = r.nodes.len();
            r.nodes.push(AmfNode::Object {
                class_name: None,
                entries: vec![],
            });
            let mut entries = Vec::new();
            let mut seen = HashSet::new();
            while r.pos < r.data.len() {
                r.budget.items(1)?;
                let prop_name = if format == 0 {
                    let klen = r.u16()? as usize;
                    r.text(klen)?
                } else {
                    r.string3()?
                };
                if prop_name.is_empty() {
                    return Err(fail("SOL property name cannot be empty"));
                }
                if !seen.insert(prop_name.clone()) {
                    return Err(fail("duplicate SOL property name"));
                }
                let val = r.value(format, 1)?;
                let trailer = r.byte()?;
                if trailer != 0 {
                    return Err(fail("SOL property entry must end with 0x00 trailer"));
                }
                entries.push((prop_name, val));
            }
            r.nodes[root_id] = AmfNode::Object {
                class_name: None,
                entries,
            };
            Ok((name, format, root_id))
        })()
        .map_err(|mut err| {
            err.offset = r.pos;
            err
        })?;
        let (name, format, root_id) = result;
        Ok((
            name,
            format,
            AmfDecoded {
                graph: AmfGraph {
                    root: AmfValue::Ref(root_id),
                    nodes: r.nodes,
                },
                consumed: r.pos,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sol_binary_container_roundtrips_amf0_and_amf3_with_typed_aliases() {
        let graph = AmfGraph {
            root: AmfValue::Ref(0),
            nodes: vec![
                AmfNode::Object {
                    class_name: None,
                    entries: vec![
                        ("score".into(), AmfValue::Number("4200".into())),
                        ("player".into(), AmfValue::String("Ada".into())),
                        ("profile".into(), AmfValue::Ref(1)),
                    ],
                },
                AmfNode::Object {
                    class_name: Some("com.example.SaveProfile".into()),
                    entries: vec![
                        ("level".into(), AmfValue::Number("7".into())),
                        ("active".into(), AmfValue::Bool(true)),
                    ],
                },
            ],
        };

        for format in [0u8, 3u8] {
            let bytes = graph.encode_sol("arcade/save", format).unwrap();
            assert_eq!(&bytes[0..2], &[0x00, 0xBF]);
            assert_eq!(&bytes[6..10], b"TCSO");
            let (name, decoded_format, decoded) = AmfDecoded::decode_sol(&bytes).unwrap();
            assert_eq!(name, "arcade/save");
            assert_eq!(decoded_format, format);
            assert_eq!(decoded.consumed, bytes.len());
            assert_eq!(decoded.graph, graph);
        }
    }

    #[test]
    fn amf3_vectors_dictionary_and_externalizable_roundtrip_wire_and_sol() {
        let ext_bytes = [0xDE, 0xAD, 0xBE, 0xEF];
        let ext_b64 = STANDARD.encode(ext_bytes);
        let graph = AmfGraph {
            root: AmfValue::Ref(0),
            nodes: vec![
                AmfNode::Object {
                    class_name: None,
                    entries: vec![
                        ("ints".into(), AmfValue::Ref(1)),
                        ("ints_ref".into(), AmfValue::Ref(1)),
                        ("uints".into(), AmfValue::Ref(2)),
                        ("nums".into(), AmfValue::Ref(3)),
                        ("objs".into(), AmfValue::Ref(4)),
                        ("dict".into(), AmfValue::Ref(5)),
                        ("ext_a".into(), AmfValue::Ref(6)),
                        ("ext_a_ref".into(), AmfValue::Ref(6)),
                        ("ext_b".into(), AmfValue::Ref(7)),
                    ],
                },
                AmfNode::VectorInt {
                    fixed: true,
                    values: vec![-2_147_483_648, -1, 0, 2_147_483_647],
                },
                AmfNode::VectorUint {
                    fixed: false,
                    values: vec![0, 42, 4_294_967_295],
                },
                AmfNode::VectorNumber {
                    fixed: true,
                    values: vec![
                        "-0".into(),
                        "NaN".into(),
                        "Infinity".into(),
                        "3.141592653589793".into(),
                    ],
                },
                AmfNode::VectorObject {
                    fixed: false,
                    type_name: "*".into(),
                    values: vec![
                        AmfValue::String("head".into()),
                        AmfValue::Ref(4),
                        AmfValue::Ref(6),
                    ],
                },
                AmfNode::Dictionary {
                    weak_keys: true,
                    entries: vec![
                        (AmfValue::Ref(1), AmfValue::String("by_vec".into())),
                        (AmfValue::Ref(5), AmfValue::Ref(5)),
                        (AmfValue::Number("9".into()), AmfValue::Bool(true)),
                    ],
                },
                AmfNode::Externalizable {
                    class_name: "com.example.Packet".into(),
                    base64: ext_b64.clone(),
                    ext_token: None,
                },
                AmfNode::Externalizable {
                    class_name: "com.example.Packet".into(),
                    base64: STANDARD.encode([0x11, 0x22]),
                    ext_token: None,
                },
            ],
        };

        for format in [3u8, 0u8] {
            let encoded = amf_encode(format, &graph).unwrap();
            let mut ext_calls = Vec::new();
            let mut reader = |cls: &str, rem: &[u8]| -> Result<(usize, Option<usize>), String> {
                assert_eq!(cls, "com.example.Packet");
                let len = if rem.starts_with(&ext_bytes) { 4 } else { 2 };
                let tok = ext_calls.len();
                ext_calls.push((cls.to_string(), rem[..len].to_vec()));
                Ok((len, Some(tok)))
            };
            let decoded = AmfDecoded::decode_with_ext(format, &encoded, Some(&mut reader)).unwrap();
            assert_eq!(decoded.consumed, encoded.len());
            assert_eq!(ext_calls.len(), 2);
            assert_eq!(decoded.graph.nodes[1], graph.nodes[1]);
            assert_eq!(decoded.graph.nodes[2], graph.nodes[2]);
            assert_eq!(decoded.graph.nodes[3], graph.nodes[3]);
            assert_eq!(
                decoded.graph.nodes[4],
                AmfNode::VectorObject {
                    fixed: false,
                    type_name: "*".into(),
                    values: vec![
                        AmfValue::String("head".into()),
                        AmfValue::Ref(4),
                        AmfValue::Ref(5),
                    ],
                }
            );
            assert_eq!(
                decoded.graph.nodes[5],
                AmfNode::Externalizable {
                    class_name: "com.example.Packet".into(),
                    base64: ext_b64.clone(),
                    ext_token: Some(0),
                }
            );
            assert_eq!(
                decoded.graph.nodes[6],
                AmfNode::Dictionary {
                    weak_keys: true,
                    entries: vec![
                        (AmfValue::Ref(1), AmfValue::String("by_vec".into())),
                        (AmfValue::Ref(6), AmfValue::Ref(6)),
                        (AmfValue::Number("9".into()), AmfValue::Bool(true)),
                    ],
                }
            );
            assert_eq!(
                decoded.graph.nodes[7],
                AmfNode::Externalizable {
                    class_name: "com.example.Packet".into(),
                    base64: STANDARD.encode([0x11, 0x22]),
                    ext_token: Some(1),
                }
            );

            let sol = graph.encode_sol("ext/save", format).unwrap();
            let mut sol_calls = 0usize;
            let mut sol_reader =
                |cls: &str, rem: &[u8]| -> Result<(usize, Option<usize>), String> {
                    assert_eq!(cls, "com.example.Packet");
                    let len = if rem.starts_with(&ext_bytes) { 4 } else { 2 };
                    let tok = sol_calls;
                    sol_calls += 1;
                    Ok((len, Some(tok)))
                };
            let (sol_name, sol_fmt, sol_dec) =
                AmfDecoded::decode_sol_with_ext(&sol, Some(&mut sol_reader)).unwrap();
            assert_eq!(sol_name, "ext/save");
            assert_eq!(sol_fmt, format);
            assert_eq!(sol_dec.consumed, sol.len());
            assert_eq!(sol_calls, 2);

            let mut off_calls = Vec::new();
            let mut off_reader =
                |cls: &str, offset: usize| -> Result<(usize, Option<usize>), String> {
                    assert_eq!(cls, "com.example.Packet");
                    let rem = &encoded[offset..];
                    let len = if rem.starts_with(&ext_bytes) { 4 } else { 2 };
                    let tok = off_calls.len();
                    off_calls.push((offset, rem[..len].to_vec()));
                    Ok((len, Some(tok)))
                };
            let decoded_off =
                AmfDecoded::decode_with_ext_offset(format, &encoded, Some(&mut off_reader))
                    .unwrap();
            assert_eq!(decoded_off, decoded);
            assert_eq!(off_calls.len(), 2);

            let mut sol_off_calls = Vec::new();
            let mut sol_off_reader =
                |cls: &str, offset: usize| -> Result<(usize, Option<usize>), String> {
                    assert_eq!(cls, "com.example.Packet");
                    let rem = &sol[offset..];
                    let len = if rem.starts_with(&ext_bytes) { 4 } else { 2 };
                    let tok = sol_off_calls.len();
                    sol_off_calls.push(offset);
                    Ok((len, Some(tok)))
                };
            let (sol_off_name, sol_off_fmt, sol_off_dec) =
                AmfDecoded::decode_sol_with_ext_offset(&sol, Some(&mut sol_off_reader)).unwrap();
            assert_eq!(sol_off_name, sol_name);
            assert_eq!(sol_off_fmt, sol_fmt);
            assert_eq!(sol_off_dec, sol_dec);
            assert_eq!(sol_off_calls.len(), 2);
            assert!(sol_off_calls[0] >= 18 && sol_off_calls[1] > sol_off_calls[0]);
        }
    }
}
