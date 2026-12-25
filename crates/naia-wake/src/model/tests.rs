//! Damaged model files must be rejected with an error, never a panic.
use super::*;

const GOOD: &[u8] = include_bytes!("../../../../models/naia-wake.naia");

/// File contents without a CRC -> file with a correct CRC, so that the checks after the CRC are tested too.
fn seal(body: &[u8]) -> Vec<u8> {
    [body, &crc32(body).to_le_bytes()].concat()
}

fn body() -> Vec<u8> {
    GOOD[..GOOD.len() - 4].to_vec()
}

fn meta_len() -> usize {
    u32::from_le_bytes(GOOD[8..12].try_into().unwrap()) as usize
}

fn with_meta(meta: &[u8]) -> Vec<u8> {
    let len = (meta.len() as u32).to_le_bytes();
    seal(&[&GOOD[..8], &len, meta, &GOOD[12 + meta_len()..GOOD.len() - 4]].concat())
}

/// Start of every weight, plus the end of the last one.
fn tensors() -> Vec<usize> {
    let body = body();
    let mut at = vec![12 + meta_len()];
    while *at.last().unwrap() < body.len() {
        let i = at[at.len() - 1];
        let dims = usize::from(body[i + 1]);
        let n: usize = body[i + 2..][..4 * dims]
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()) as usize)
            .product();
        at.push(i + 2 + 4 * dims + n * if body[i] == 1 { 2 } else { 4 });
    }
    assert_eq!(*at.last().unwrap(), body.len());
    at
}

#[track_caller]
fn rejects(bytes: &[u8], what: &str) {
    assert!(matches!(Model::from_bytes(bytes), Err(Error::InvalidModel(_))), "{what} was accepted");
}

/// Like `rejects(&seal(body))`, without computing the CRC of 5.9 MB for every attempt.
#[track_caller]
fn rejects_body(body: &[u8], what: &str) {
    assert!(matches!(Model::parse(Reader { data: &body[8..] }), Err(Error::InvalidModel(_))), "{what} was accepted");
}

#[test]
fn accepts_the_real_file() {
    assert_eq!(seal(&body()), GOOD);
    let model = Model::from_bytes(GOOD).unwrap();
    assert!(!model.version().is_empty());
    assert_eq!(model.version(), Model::bundled().version());
}

#[test]
fn bundled_shares_weights() {
    let (a, b) = (Model::bundled(), Model::bundled());
    assert!(Arc::ptr_eq(&a.0, &b.0) && Arc::ptr_eq(&a.0, &a.clone().0));
}

#[test]
fn rejects_files_that_are_not_models() {
    let lfs = b"version https://git-lfs.github.com/spec/v1\noid sha256:4d7a2146\nsize 5903150\n";
    for bytes in [&b""[..], b"N", b"NAIA", &GOOD[..15], &[0; 16], &[0xff; 4096], lfs] {
        rejects(bytes, "not a model");
        rejects(&seal(bytes), "not a model, correct CRC");
    }
}

#[test]
fn rejects_other_formats() {
    for format in [0, FORMAT + 1, u32::MAX] {
        let mut b = body();
        b[4..8].copy_from_slice(&format.to_le_bytes());
        // The version is checked before the CRC: a new format may have its own check.
        assert_eq!(Model::from_bytes(&b).err(), Some(Error::UnsupportedModelVersion(format)));
        assert_eq!(Model::from_bytes(&seal(&b)).err(), Some(Error::UnsupportedModelVersion(format)));
    }
}

#[test]
fn rejects_truncated_files() {
    let body = body();
    let starts = tensors();
    for &at in &starts {
        // Exactly at a weight boundary, in the middle of a weight header, and inside its data.
        for cut in [at, at + 1, at + 11] {
            if cut < body.len() {
                rejects_body(&body[..cut], "truncated");
            }
        }
    }
    for cut in [starts[0], starts[1] + 1, starts[starts.len() / 2], body.len() - 1] {
        rejects(&GOOD[..cut], "truncated");
        rejects(&seal(&body[..cut]), "truncated, correct CRC");
    }
    rejects(&GOOD[..GOOD.len() - 1], "one byte short");
    rejects(&seal(&[&body[..], &[0]].concat()), "one byte too many");
}

#[test]
fn rejects_wrong_shapes() {
    let mut body = body();
    let starts = tensors();
    for &at in &starts[..starts.len() - 1] {
        let dims = usize::from(body[at + 1]);
        for (i, name) in [(at, "type"), (at + 1, "number of dimensions")]
            .into_iter()
            .chain((0..dims).map(|d| (at + 2 + 4 * d, "dimension")))
        {
            let old = body[i];
            body[i] = old ^ 2;
            rejects_body(&body, name);
            body[i] = old;
        }
    }
}

/// One changed byte anywhere is caught by the CRC. If the CRC is corrected as well, the file may pass (weight values
/// cannot be checked), but loading and using it must not panic.
#[test]
fn survives_flipped_bytes() {
    let mut body = body();
    let tail = &GOOD[GOOD.len() - 4..];
    let last = body.len() - 1;
    for i in (0..80).map(|i| i * 13).chain((0..80).map(|i| i * (last / 79) - i)).chain([last]) {
        body[i] ^= 0xff;
        if !(4..8).contains(&i) {
            rejects(&[&body[..], tail].concat(), "flipped byte");
        }
        if let Ok(model) = Model::from_bytes(&seal(&body)) {
            let mut d = crate::Detector::new(&model, crate::Config::default());
            d.push(&[0.1; 16_000], 16_000).unwrap();
        }
        body[i] ^= 0xff;
    }
}

#[test]
fn rejects_bad_metadata() {
    let meta = std::str::from_utf8(&GOOD[12..][..meta_len()]).unwrap();
    assert!(Model::from_bytes(&with_meta(meta.as_bytes())).is_ok());
    for key in ["version", "threshold_normal", "threshold_high", "context"] {
        let replace = |new: &str| {
            let lines = meta.lines().map(|l| if l.starts_with(&format!("{key}=")) { new } else { l });
            with_meta(lines.collect::<Vec<_>>().join("\n").as_bytes())
        };
        rejects(&replace(""), key);
        if key != "version" {
            for value in ["", "abc", "nan", "inf"] {
                rejects(&replace(&format!("{key}={value}")), key);
            }
        }
    }
    rejects(&with_meta(b""), "empty metadata");
    rejects(&with_meta(&[0xff; 64]), "metadata is not UTF-8");
    for len in [0, 1, meta_len() as u32 - 1, meta_len() as u32 + 1, GOOD.len() as u32, u32::MAX] {
        let mut b = body();
        b[8..12].copy_from_slice(&len.to_le_bytes());
        rejects(&seal(&b), "wrong metadata length");
    }
}
