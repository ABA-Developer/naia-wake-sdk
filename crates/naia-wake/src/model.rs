//! The `.naia` model file: metadata, weights, and the code that reads them.
use std::sync::{Arc, Mutex, PoisonError};

use crate::engine::{Engine, Scratch, State, CONTEXT, OUT};
use crate::Error;

const MAGIC: &[u8; 4] = b"NAIA";
const FORMAT: u32 = 1;

/// A model that is ready to use. `clone()` is cheap and shares the same weights.
#[derive(Clone)]
pub struct Model(pub(crate) Arc<Shared>);

pub(crate) struct Shared {
    pub engine: Engine,
    pub threshold_normal: f32, // logit
    pub threshold_high: f32,   // logit
    version: String,
    // 0.6 MB of working space per running step, used in turn by all detectors.
    scratch: Mutex<Vec<Scratch>>,
}

impl Shared {
    pub fn step(&self, state: &mut State, features: &[f32]) -> [f32; OUT] {
        let mut scratch = self.pool().pop().unwrap_or_else(Scratch::new);
        let scores = self.engine.step(state, &mut scratch, features);
        self.pool().push(scratch);
        scores
    }

    fn pool(&self) -> std::sync::MutexGuard<'_, Vec<Scratch>> {
        self.scratch.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Model {
    /// The model embedded in the SDK. Later calls share its weights as long as something still uses them.
    #[cfg(feature = "bundled-model")]
    pub fn bundled() -> Self {
        use std::sync::Weak;
        static BYTES: &[u8] = include_bytes!("../../../models/naia-wake.naia");
        static CACHE: Mutex<Weak<Shared>> = Mutex::new(Weak::new());
        let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(shared) = cache.upgrade() {
            return Self(shared);
        }
        let model = Self::from_bytes(BYTES).expect("the bundled model is damaged");
        *cache = Arc::downgrade(&model.0);
        model
    }

    /// Loads a model from the contents of a `.naia` file.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() < 16 || &bytes[..4] != MAGIC {
            return Err(Error::InvalidModel("not a .naia file"));
        }
        let (body, crc) = bytes.split_at(bytes.len() - 4);
        let mut r = Reader { data: &body[4..] };
        let format = r.u32()?;
        if format != FORMAT {
            return Err(Error::UnsupportedModelVersion(format));
        }
        if crc32(body).to_le_bytes() != crc {
            return Err(Error::InvalidModel("the file is damaged or truncated"));
        }
        Self::parse(r)
    }

    /// Metadata and weights, after the CRC check.
    fn parse(mut r: Reader) -> Result<Self, Error> {
        let len = r.u32()? as usize;
        let meta = std::str::from_utf8(r.take(len)?).map_err(|_| Error::InvalidModel("metadata is not UTF-8"))?;
        let field = |key: &str| {
            meta.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .ok_or(Error::InvalidModel("incomplete metadata"))
        };
        let number = |key: &str| {
            field(key)?.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or(Error::InvalidModel("invalid threshold"))
        };
        if field("context")? != CONTEXT.to_string() {
            return Err(Error::InvalidModel("the head context length differs from the engine"));
        }
        let shared = Shared {
            version: field("version")?.to_string(),
            threshold_normal: number("threshold_normal")?,
            threshold_high: number("threshold_high")?,
            engine: Engine::read(&mut r)?,
            scratch: Mutex::new(Vec::new()),
        };
        if !r.data.is_empty() {
            return Err(Error::InvalidModel("unexpected data at the end"));
        }
        Ok(Self(Arc::new(shared)))
    }

    /// Version of the model, not of the SDK.
    pub fn version(&self) -> &str {
        &self.0.version
    }
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model").field("version", &self.0.version).finish_non_exhaustive()
    }
}

/// Reads a `.naia` file: each tensor = type (0 f32, 1 f16), number of dimensions, u32 dimensions, then the data.
pub(crate) struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (a, b) = self.data.split_at_checked(n).ok_or(Error::InvalidModel("truncated file"))?;
        self.data = b;
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32, Error> {
        Ok(self.take(4)?.try_into().map(u32::from_le_bytes).unwrap_or_default())
    }

    pub fn tensor(&mut self, shape: &[usize]) -> Result<Vec<f32>, Error> {
        let head = self.take(2)?;
        let (kind, dims) = (head[0], usize::from(head[1]));
        if dims != shape.len() {
            return Err(Error::InvalidModel("wrong weight shape"));
        }
        for want in shape {
            if self.u32()? as usize != *want {
                return Err(Error::InvalidModel("wrong weight shape"));
            }
        }
        let n: usize = shape.iter().product();
        match kind {
            0 => Ok(self.take(4 * n)?.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()),
            1 => Ok(self.take(2 * n)?.chunks_exact(2).map(|c| half(u16::from_le_bytes([c[0], c[1]]))).collect()),
            _ => Err(Error::InvalidModel("unknown weight type")),
        }
    }
}

/// f16 -> f32.
fn half(h: u16) -> f32 {
    let (sign, exp, frac) = ((h as u32 & 0x8000) << 16, h as u32 >> 10 & 31, h as u32 & 0x3ff);
    if exp == 0 {
        return f32::from_bits(sign | 0x3f80_0000) * frac as f32 * 2f32.powi(-24);
    }
    f32::from_bits(sign | (exp + 112) << 23 | frac << 13)
}

/// The same CRC-32 as `zlib.crc32` in Python.
fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        *t = (0..8).fold(i as u32, |c, _| if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 });
    }
    !data.iter().fold(!0, |c, b| table[((c ^ u32::from(*b)) & 0xff) as usize] ^ (c >> 8))
}

#[cfg(test)]
mod tests;
