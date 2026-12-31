//! Pure-Rust Ed448 (RFC 8032 §5.2) verification: the classical half of
//! the RFC 9980 ML-DSA-87+Ed448 composite (algorithm 31, the CNSA 2.0
//! profile arm, spec 09 §5c).
//!
//! The curve arithmetic is `ed448-goldilocks` (the Goldilocks field);
//! this module is the RFC 8032 §5.2.7 verification equation over it:
//! with dom4(0, "") = "SigEd448" ‖ 0x00 ‖ 0x00, k = SHAKE256(dom4 ‖ R ‖
//! A ‖ M) mod L, check [S]B = R + [k]A. Decoding is strict: both A and R
//! must be canonical (y < p, the seven low bits of the final byte zero)
//! and torsion-free, and S must be canonical (S < L) — a malleable or
//! small-order encoding is refused, never accepted.

use ed448_goldilocks::curve::edwards::CompressedEdwardsY;
use ed448_goldilocks::curve::ExtendedPoint;
use ed448_goldilocks::Scalar;
use sha3::digest::{ExtendableOutput, Update, XofReader};
use sha3::Shake256;

/// The Ed448 public key encoding (RFC 8032 §5.2.2).
pub const PUBLIC_KEY_LEN: usize = 57;
/// The Ed448 signature encoding: R (57) ‖ S (57).
pub const SIGNATURE_LEN: usize = 114;

/// The order of the Ed448 base point L, little-endian (RFC 8032 §5.2).
const L_LE: [u8; 57] = [
    0xf3, 0x44, 0x58, 0xab, 0x92, 0xc2, 0x78, 0x23, 0x55, 0x8f, 0xc5, 0x8d, 0x72, 0xc2, 0x6c, 0x21,
    0x90, 0x36, 0xd6, 0xae, 0x49, 0xdb, 0x4e, 0xc4, 0xe9, 0x23, 0xca, 0x7c, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x3f, 0x00,
];

/// The field prime p = 2^448 − 2^224 − 1, little-endian.
const P_LE: [u8; 56] = {
    let mut p = [0xffu8; 56];
    p[28] = 0xfe;
    p
};

/// True when a 57-byte Ed448 point encoding is canonical: the seven low
/// bits of the final byte are zero (the high bit is the x sign) and the
/// y coordinate is below the field prime.
fn canonical_point_encoding(bytes: &[u8; 57]) -> bool {
    if bytes[56] & 0x7f != 0 {
        return false;
    }
    let mut y = [0u8; 56];
    y.copy_from_slice(&bytes[..56]);
    // Little-endian compare from the most significant byte.
    for i in (0..56).rev() {
        if y[i] < P_LE[i] {
            return true;
        }
        if y[i] > P_LE[i] {
            return false;
        }
    }
    // y == p is not a field element.
    false
}

/// Decode a 57-byte point into a torsion-free point, or `None` when the
/// encoding is non-canonical, off the curve, or carries a torsion
/// component.
fn decode_point(bytes: &[u8; 57]) -> Option<ExtendedPoint> {
    if !canonical_point_encoding(bytes) {
        return None;
    }
    let point = CompressedEdwardsY(*bytes).decompress()?;
    if !point.is_torsion_free() {
        return None;
    }
    Some(point)
}

/// True when the 57-byte little-endian scalar S is canonical: S < L.
fn scalar_below_order(s: &[u8; 57]) -> bool {
    for i in (0..57).rev() {
        if s[i] < L_LE[i] {
            return true;
        }
        if s[i] > L_LE[i] {
            return false;
        }
    }
    false
}

/// Verify an Ed448 PureEdDSA signature (no prehash, empty context) over
/// `message` under `public`. Any malformed encoding answers `false`
/// (never a panic, never an accept).
pub fn verify(public: &[u8; PUBLIC_KEY_LEN], message: &[u8], signature: &[u8]) -> bool {
    if signature.len() != SIGNATURE_LEN {
        return false;
    }
    let mut r_bytes = [0u8; 57];
    r_bytes.copy_from_slice(&signature[..57]);
    let mut s_bytes = [0u8; 57];
    s_bytes.copy_from_slice(&signature[57..]);
    if !scalar_below_order(&s_bytes) {
        return false;
    }
    let Some(a) = decode_point(public) else {
        return false;
    };
    let Some(r) = decode_point(&r_bytes) else {
        return false;
    };
    let mut s_le = [0u8; 56];
    s_le.copy_from_slice(&s_bytes[..56]);
    let s = Scalar::from_bytes(s_le);

    let mut hasher = Shake256::default();
    hasher.update(b"SigEd448");
    hasher.update(&[0x00, 0x00]);
    hasher.update(&r_bytes);
    hasher.update(public);
    hasher.update(message);
    let mut wide = [0u8; 114];
    hasher.finalize_xof().read(&mut wide);
    let k = Scalar::from_bytes_mod_order_wide(&wide);

    let lhs = ExtendedPoint::generator().scalar_mul(&s);
    let rhs = r.add(&a.scalar_mul(&k));
    lhs.compress().0 == rhs.compress().0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_encodings_are_strict() {
        let mut ok = [0u8; 57];
        ok[0] = 1; // y = 1 is below p
        assert!(canonical_point_encoding(&ok));
        let mut non_canonical_bits = ok;
        non_canonical_bits[56] = 0x01;
        assert!(!canonical_point_encoding(&non_canonical_bits));
        // y == p is not a field element; y = p - 1 is canonical.
        let mut y_eq_p = [0u8; 57];
        y_eq_p[..56].copy_from_slice(&P_LE);
        assert!(!canonical_point_encoding(&y_eq_p));
        let mut y_below_p = y_eq_p;
        y_below_p[0] = P_LE[0] - 1;
        assert!(canonical_point_encoding(&y_below_p));
        assert!(scalar_below_order(&[0u8; 57]));
        assert!(!scalar_below_order(&L_LE));
        let mut over = L_LE;
        over[0] = over[0].wrapping_add(1);
        assert!(!scalar_below_order(&over), "L + 1 is not below L");
        let mut over2 = L_LE;
        over2[56] = 0x01;
        assert!(!scalar_below_order(&over2));
    }

    #[test]
    fn garbage_signature_never_verifies() {
        assert!(!verify(&[0u8; 57], b"msg", &[0u8; 114]));
        assert!(!verify(&[1u8; 57], b"msg", &[2u8; 113]));
        assert!(!verify(&[1u8; 57], b"msg", &[0xffu8; 114]));
    }
}
