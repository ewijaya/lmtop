//! Allowlisted paths in agy 1.5.21 step and generation metadata.

use super::wire::{Invalid, Value, field, walk};
use crate::domain::{TokenCounts, model_effort};
use chrono::{DateTime, Utc};

pub(super) struct Step {
    pub at: DateTime<Utc>,
    pub usage: Usage,
    pub generation_idx: Option<i64>,
}

pub(super) struct Usage {
    pub model: u64,
    pub response: Vec<u8>,
    pub tokens: TokenCounts,
    pub upstream: Option<String>,
}

pub(super) fn step(data: &[u8]) -> Result<Option<Step>, Invalid> {
    let Some(usage) = field(data, 9)? else {
        return Ok(None);
    };
    let mut model = None;
    let mut input = None;
    let mut output = None;
    let mut response = None;
    let mut upstream = None;
    let mut tokens = TokenCounts::default();
    walk(usage.bytes()?, |n, v| {
        match n {
            1 => model = Some(v.number()?),
            2 => input = Some(v.number()?),
            3 => output = Some(v.number()?),
            5 => tokens.cached_input = v.number()?,
            6 => {
                upstream = Some(match v.number()? {
                    24 => "google".into(),
                    26 => "anthropic".into(),
                    id => id.to_string(),
                })
            }
            7 => response = Some(v.bytes()?),
            9 => tokens.reasoning = v.number()?,
            10 => {
                v.number()?;
            } // Visible output is already in field 3.
            n if (2..=20).contains(&n) => {
                if let Value::Number(value) = v {
                    tokens.other.insert(format!("agy_field_{n}"), value);
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    tokens.input = input.ok_or(Invalid)?;
    tokens.output = output.ok_or(Invalid)?;
    let response = response
        .filter(|id| !id.is_empty())
        .ok_or(Invalid)?
        .to_vec();
    let time = field(data, 1)?.ok_or(Invalid)?.bytes()?;
    let seconds = i64::try_from(field(time, 1)?.ok_or(Invalid)?.number()?).map_err(|_| Invalid)?;
    let nanos = field(time, 2)?.map(Value::number).transpose()?.unwrap_or(0);
    let at = DateTime::from_timestamp(seconds, u32::try_from(nanos).map_err(|_| Invalid)?)
        .filter(|t| t.timestamp() > 0)
        .ok_or(Invalid)?;
    let generation_idx = field(data, 20)?
        .map(|link| {
            let n = field(link.bytes()?, 3)?
                .map(Value::number)
                .transpose()?
                .unwrap_or(0);
            i64::try_from(n).map_err(|_| Invalid)
        })
        .transpose()?;
    Ok(Some(Step {
        at,
        generation_idx,
        usage: Usage {
            model: model.ok_or(Invalid)?,
            response,
            tokens,
            upstream,
        },
    }))
}

#[derive(Clone)]
pub(super) struct Model {
    pub name: String,
    pub context_window: Option<u64>,
}

fn identifier(data: &[u8]) -> Result<&str, Invalid> {
    if data.is_empty()
        || data.len() > 128
        || !data
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(b))
    {
        return Err(Invalid);
    }
    std::str::from_utf8(data).map_err(|_| Invalid)
}

pub(super) fn resolve(data: &[u8], usage: &Usage) -> Result<(Model, Option<String>), Invalid> {
    let first = field(data, 1)?.ok_or(Invalid)?.bytes()?;
    let identity = field(first, 4)?.ok_or(Invalid)?.bytes()?;
    if field(identity, 7)?.ok_or(Invalid)?.bytes()? != usage.response
        || field(identity, 1)?.ok_or(Invalid)?.number()? != usage.model
    {
        return Err(Invalid);
    }
    let name = identifier(field(first, 19)?.ok_or(Invalid)?.bytes()?)?.to_owned();
    let extra = field(data, 3)?
        .map(Value::bytes)
        .transpose()?
        .unwrap_or_default();
    let context_window = field(extra, 6)?
        .map(Value::number)
        .transpose()?
        .filter(|&n| n > 0);
    let effort = field(extra, 28)?
        .map(|v| identifier(v.bytes()?))
        .transpose()?
        .and_then(model_effort)
        .map(str::to_owned);
    Ok((
        Model {
            name,
            context_window,
        },
        effort,
    ))
}
