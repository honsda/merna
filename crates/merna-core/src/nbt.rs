//! Minimal NBT: a direct byte writer for chunks and a generic value tree for `level.dat`
//! patching and verification. No tag object graph on the hot path.

pub const TAG_END: u8 = 0;
pub const TAG_BYTE: u8 = 1;
pub const TAG_SHORT: u8 = 2;
pub const TAG_INT: u8 = 3;
pub const TAG_LONG: u8 = 4;
pub const TAG_FLOAT: u8 = 5;
pub const TAG_DOUBLE: u8 = 6;
pub const TAG_BYTE_ARRAY: u8 = 7;
pub const TAG_STRING: u8 = 8;
pub const TAG_LIST: u8 = 9;
pub const TAG_COMPOUND: u8 = 10;
pub const TAG_INT_ARRAY: u8 = 11;
pub const TAG_LONG_ARRAY: u8 = 12;

#[inline]
pub fn w_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}
#[inline]
pub fn w_i16(out: &mut Vec<u8>, v: i16) {
    out.extend_from_slice(&v.to_be_bytes());
}
#[inline]
pub fn w_i32(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_be_bytes());
}
#[inline]
pub fn w_i64(out: &mut Vec<u8>, v: i64) {
    out.extend_from_slice(&v.to_be_bytes());
}
#[inline]
pub fn w_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_be_bytes());
}
#[inline]
pub fn w_f64(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&v.to_be_bytes());
}
/// NBT string: unsigned 16-bit length + modified UTF-8 bytes.
#[inline]
pub fn w_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}
/// Tag header: type byte + name.
#[inline]
pub fn w_tag(out: &mut Vec<u8>, tag: u8, name: &str) {
    out.push(tag);
    w_str(out, name);
}

// ---------------------------------------------------------------------------
// Generic value tree (level.dat patching, verification)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    Str(String),
    List(Vec<Value>),
    Compound(Vec<(String, Value)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Value {
    pub fn as_compound(&self) -> Option<&Vec<(String, Value)>> {
        match self {
            Value::Compound(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_compound_mut(&mut self) -> Option<&mut Vec<(String, Value)>> {
        match self {
            Value::Compound(v) => Some(v),
            _ => None,
        }
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_compound()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.as_compound_mut()?
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
    /// Replace `key` if present, otherwise append it.
    pub fn set(&mut self, key: &str, value: Value) {
        if let Some(c) = self.as_compound_mut() {
            if let Some(slot) = c.iter_mut().find(|(k, _)| k == key) {
                slot.1 = value;
            } else {
                c.push((key.to_string(), value));
            }
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Byte(v) => Some(*v as i64),
            Value::Short(v) => Some(*v as i64),
            Value::Int(v) => Some(*v as i64),
            Value::Long(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_i32(&self) -> Option<i32> {
        self.as_i64().map(|v| v as i32)
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float(v) => Some(*v as f64),
            Value::Double(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&Vec<Value>> {
        match self {
            Value::List(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_long_array(&self) -> Option<&Vec<i64>> {
        match self {
            Value::LongArray(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_int_array(&self) -> Option<&Vec<i32>> {
        match self {
            Value::IntArray(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_byte_array(&self) -> Option<&Vec<u8>> {
        match self {
            Value::ByteArray(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_short(&self) -> Option<i16> {
        match self {
            Value::Short(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_byte(&self) -> Option<i8> {
        match self {
            Value::Byte(v) => Some(*v),
            _ => None,
        }
    }
}

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.p + n > self.d.len() {
            return Err(format!(
                "nbt: unexpected end of data at offset {} (need {n} bytes, len {})",
                self.p,
                self.d.len()
            ));
        }
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> Result<String, String> {
        let n = self.u16()? as usize;
        let s = self.take(n)?;
        Ok(String::from_utf8_lossy(s).into_owned())
    }
    fn payload(&mut self, tag: u8) -> Result<Value, String> {
        Ok(match tag {
            TAG_BYTE => Value::Byte(self.u8()? as i8),
            TAG_SHORT => Value::Short(self.i16()?),
            TAG_INT => Value::Int(self.i32()?),
            TAG_LONG => Value::Long(self.i64()?),
            TAG_FLOAT => Value::Float(self.f32()?),
            TAG_DOUBLE => Value::Double(self.f64()?),
            TAG_BYTE_ARRAY => {
                let n = self.i32()?;
                if n < 0 {
                    return Err("nbt: negative array length".into());
                }
                Value::ByteArray(self.take(n as usize)?.to_vec())
            }
            TAG_STRING => Value::Str(self.string()?),
            TAG_LIST => {
                let elem = self.u8()?;
                let n = self.i32()?;
                if n < 0 {
                    return Err("nbt: negative list length".into());
                }
                let mut v = Vec::with_capacity(n.min(1 << 20) as usize);
                for _ in 0..n {
                    v.push(self.payload(elem)?);
                }
                Value::List(v)
            }
            TAG_COMPOUND => {
                let mut v = Vec::new();
                loop {
                    let t = self.u8()?;
                    if t == TAG_END {
                        break;
                    }
                    let name = self.string()?;
                    let val = self.payload(t)?;
                    v.push((name, val));
                }
                Value::Compound(v)
            }
            TAG_INT_ARRAY => {
                let n = self.i32()?;
                if n < 0 {
                    return Err("nbt: negative array length".into());
                }
                let mut v = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    v.push(self.i32()?);
                }
                Value::IntArray(v)
            }
            TAG_LONG_ARRAY => {
                let n = self.i32()?;
                if n < 0 {
                    return Err("nbt: negative array length".into());
                }
                let mut v = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    v.push(self.i64()?);
                }
                Value::LongArray(v)
            }
            other => {
                return Err(format!(
                    "nbt: unknown tag type {other} at offset {}",
                    self.p
                ))
            }
        })
    }
}

/// Parse a root compound: returns `(root_name, value)`.
pub fn read_root(data: &[u8]) -> Result<(String, Value), String> {
    let mut r = Reader { d: data, p: 0 };
    let tag = r.u8()?;
    if tag != TAG_COMPOUND {
        return Err(format!("nbt: root tag is {tag}, expected compound"));
    }
    let name = r.string()?;
    let value = r.payload(TAG_COMPOUND)?;
    Ok((name, value))
}

/// Parse a root compound and ignore its name.
pub fn read_compound(data: &[u8]) -> Result<Value, String> {
    read_root(data).map(|(_, v)| v)
}

fn value_type(v: &Value) -> u8 {
    match v {
        Value::Byte(_) => TAG_BYTE,
        Value::Short(_) => TAG_SHORT,
        Value::Int(_) => TAG_INT,
        Value::Long(_) => TAG_LONG,
        Value::Float(_) => TAG_FLOAT,
        Value::Double(_) => TAG_DOUBLE,
        Value::ByteArray(_) => TAG_BYTE_ARRAY,
        Value::Str(_) => TAG_STRING,
        Value::List(_) => TAG_LIST,
        Value::Compound(_) => TAG_COMPOUND,
        Value::IntArray(_) => TAG_INT_ARRAY,
        Value::LongArray(_) => TAG_LONG_ARRAY,
    }
}

fn write_payload(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Byte(x) => out.push(*x as u8),
        Value::Short(x) => w_i16(out, *x),
        Value::Int(x) => w_i32(out, *x),
        Value::Long(x) => w_i64(out, *x),
        Value::Float(x) => w_f32(out, *x),
        Value::Double(x) => w_f64(out, *x),
        Value::ByteArray(a) => {
            w_i32(out, a.len() as i32);
            out.extend_from_slice(a);
        }
        Value::Str(s) => w_str(out, s),
        Value::List(items) => {
            let elem = items.first().map(value_type).unwrap_or(TAG_END);
            out.push(elem);
            w_i32(out, items.len() as i32);
            for it in items {
                write_payload(out, it);
            }
        }
        Value::Compound(items) => {
            for (k, val) in items {
                out.push(value_type(val));
                w_str(out, k);
                write_payload(out, val);
            }
            out.push(TAG_END);
        }
        Value::IntArray(a) => {
            w_i32(out, a.len() as i32);
            for x in a {
                w_i32(out, *x);
            }
        }
        Value::LongArray(a) => {
            w_i32(out, a.len() as i32);
            for x in a {
                w_i64(out, *x);
            }
        }
    }
}

/// Serialise a root compound with the given name.
pub fn write_root(out: &mut Vec<u8>, name: &str, value: &Value) {
    out.push(TAG_COMPOUND);
    w_str(out, name);
    write_payload(out, value);
}
