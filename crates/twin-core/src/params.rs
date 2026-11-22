//! Calibration parameters (the A2L characteristics). Defaults, limits and addresses come from the spec.
use crate::spec::{param_def, Key, PARAMS, PARAM_COUNT};
use serde::{de, ser::SerializeMap, Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    v: [f64; PARAM_COUNT],
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParamError {
    Unknown(String),
    OutOfRange { name: &'static str, value: f64, min: f64, max: f64 },
}

impl Default for Params {
    fn default() -> Self {
        let mut v = [0.0; PARAM_COUNT];
        for p in PARAMS.iter() {
            v[p.key as usize] = p.default;
        }
        Self { v }
    }
}

impl Params {
    #[inline]
    pub fn get(&self, k: Key) -> f64 {
        self.v[k as usize]
    }
    /// Unchecked set, used by the model and by sweeps that explore outside the A2L range on purpose.
    #[inline]
    pub fn set(&mut self, k: Key, x: f64) {
        self.v[k as usize] = x;
    }
    pub fn get_by_name(&self, name: &str) -> Option<f64> {
        param_def(name).map(|p| self.get(p.key))
    }
    /// Range-checked set, as an XCP DOWNLOAD or a UI slider would do it.
    pub fn set_checked(&mut self, name: &str, x: f64) -> Result<(), ParamError> {
        let p = param_def(name).ok_or_else(|| ParamError::Unknown(name.to_string()))?;
        if !(p.min..=p.max).contains(&x) || x.is_nan() {
            return Err(ParamError::OutOfRange { name: p.name, value: x, min: p.min, max: p.max });
        }
        self.set(p.key, x);
        Ok(())
    }
    pub fn reset(&mut self, name: &str) -> Result<(), ParamError> {
        let p = param_def(name).ok_or_else(|| ParamError::Unknown(name.to_string()))?;
        self.set(p.key, p.default);
        Ok(())
    }
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, f64)> + '_ {
        PARAMS.iter().map(move |p| (p.name, self.get(p.key)))
    }
}

impl Serialize for Params {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(PARAM_COUNT))?;
        for (k, v) in self.iter() {
            m.serialize_entry(k, &v)?;
        }
        m.end()
    }
}

impl<'de> Deserialize<'de> for Params {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = BTreeMap::<String, f64>::deserialize(d)?;
        let mut p = Params::default();
        for (k, v) in m {
            let def = param_def(&k).ok_or_else(|| de::Error::custom(format!("unknown parameter {k}")))?;
            p.set(def.key, v);
        }
        Ok(p)
    }
}
