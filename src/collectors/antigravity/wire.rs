//! Borrow length-delimited fields and skip their contents unless the caller
//! explicitly descends. No schema recursion or allocation for unknown fields.

#[derive(Clone, Copy)]
pub(super) enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    Fixed,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Invalid;

impl<'a> Value<'a> {
    pub fn number(self) -> Result<u64, Invalid> {
        if let Self::Number(n) = self {
            Ok(n)
        } else {
            Err(Invalid)
        }
    }

    pub fn bytes(self) -> Result<&'a [u8], Invalid> {
        if let Self::Bytes(b) = self {
            Ok(b)
        } else {
            Err(Invalid)
        }
    }
}

fn varint(data: &mut &[u8]) -> Result<u64, Invalid> {
    let mut value = 0;
    for shift in (0..=63).step_by(7) {
        let (&byte, rest) = data.split_first().ok_or(Invalid)?;
        *data = rest;
        if shift == 63 && byte > 1 {
            return Err(Invalid);
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Ok(value);
        }
    }
    Err(Invalid)
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> Result<&'a [u8], Invalid> {
    let (value, rest) = data.split_at_checked(len).ok_or(Invalid)?;
    *data = rest;
    Ok(value)
}

pub(super) fn walk<'a>(
    mut data: &'a [u8],
    mut visit: impl FnMut(u32, Value<'a>) -> Result<(), Invalid>,
) -> Result<(), Invalid> {
    while !data.is_empty() {
        let tag = u32::try_from(varint(&mut data)?).map_err(|_| Invalid)?;
        let field = tag >> 3;
        if field == 0 {
            return Err(Invalid);
        }
        let value = match tag & 7 {
            0 => Value::Number(varint(&mut data)?),
            1 => {
                take(&mut data, 8)?;
                Value::Fixed
            }
            2 => {
                let len = usize::try_from(varint(&mut data)?).map_err(|_| Invalid)?;
                Value::Bytes(take(&mut data, len)?)
            }
            5 => {
                take(&mut data, 4)?;
                Value::Fixed
            }
            _ => return Err(Invalid),
        };
        visit(field, value)?;
    }
    Ok(())
}

pub(super) fn field(data: &[u8], wanted: u32) -> Result<Option<Value<'_>>, Invalid> {
    let mut found = None;
    walk(data, |n, v| {
        if n == wanted {
            found = Some(v);
        }
        Ok(())
    })?;
    Ok(found)
}
