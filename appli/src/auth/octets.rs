//! Primitives de l'authentification, à la main (aucune crate) : base64url, HMAC-SHA256, comparaison en temps constant, PBKDF2 et scrypt (RFC 7914), aléa.

use crate::sha256;

/// `Buffer#toString("base64url")` : sans bourrage.
pub fn b64u(o: &[u8]) -> String {
    crate::notify::smtp::base64(o).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

/// `Buffer.from(texte, "base64url")` : l'alphabet des deux variantes, arrêt au premier `=`. Un autre caractère : `None` (Node l'ignorerait ; un MAC mal formé est refusé dans les deux cas).
pub fn b64u_decode(s: &str) -> Option<Vec<u8>> {
    let mut sortie = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            sortie.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(sortie)
}

/// Octets tirés de `/dev/urandom` (`randomBytes`).
pub fn hasard(n: usize) -> Result<Vec<u8>, String> {
    let mut o = vec![0u8; n];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?, &mut o).map_err(|e| e.to_string())?;
    Ok(o)
}

pub fn hmac_sha256(cle: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if cle.len() > 64 {
        k[..32].copy_from_slice(&sha256::digest(cle));
    } else {
        k[..cle.len()].copy_from_slice(cle);
    }
    let mut interne: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    interne.extend_from_slice(msg);
    let h = sha256::digest(&interne);
    let mut externe: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    externe.extend_from_slice(&h);
    sha256::digest(&externe)
}

/// `timingSafeEqual` sur deux suites de même longueur ; longueurs différentes : faux.
pub fn egaux_temps_constant(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn pbkdf2_sha256(mdp: &[u8], sel: &[u8], iterations: u32, longueur: usize) -> Vec<u8> {
    let mut sortie = Vec::with_capacity(longueur + 32);
    let mut i = 1u32;
    while sortie.len() < longueur {
        let mut s = sel.to_vec();
        s.extend_from_slice(&i.to_be_bytes());
        let mut u = hmac_sha256(mdp, &s);
        let mut t = u;
        for _ in 1..iterations {
            u = hmac_sha256(mdp, &u);
            for (a, b) in t.iter_mut().zip(u) {
                *a ^= b;
            }
        }
        sortie.extend_from_slice(&t);
        i += 1;
    }
    sortie.truncate(longueur);
    sortie
}

fn salsa8(b: &mut [u32; 16]) {
    let mut x = *b;
    for _ in 0..4 {
        x[4] ^= x[0].wrapping_add(x[12]).rotate_left(7);
        x[8] ^= x[4].wrapping_add(x[0]).rotate_left(9);
        x[12] ^= x[8].wrapping_add(x[4]).rotate_left(13);
        x[0] ^= x[12].wrapping_add(x[8]).rotate_left(18);
        x[9] ^= x[5].wrapping_add(x[1]).rotate_left(7);
        x[13] ^= x[9].wrapping_add(x[5]).rotate_left(9);
        x[1] ^= x[13].wrapping_add(x[9]).rotate_left(13);
        x[5] ^= x[1].wrapping_add(x[13]).rotate_left(18);
        x[14] ^= x[10].wrapping_add(x[6]).rotate_left(7);
        x[2] ^= x[14].wrapping_add(x[10]).rotate_left(9);
        x[6] ^= x[2].wrapping_add(x[14]).rotate_left(13);
        x[10] ^= x[6].wrapping_add(x[2]).rotate_left(18);
        x[3] ^= x[15].wrapping_add(x[11]).rotate_left(7);
        x[7] ^= x[3].wrapping_add(x[15]).rotate_left(9);
        x[11] ^= x[7].wrapping_add(x[3]).rotate_left(13);
        x[15] ^= x[11].wrapping_add(x[7]).rotate_left(18);
        x[1] ^= x[0].wrapping_add(x[3]).rotate_left(7);
        x[2] ^= x[1].wrapping_add(x[0]).rotate_left(9);
        x[3] ^= x[2].wrapping_add(x[1]).rotate_left(13);
        x[0] ^= x[3].wrapping_add(x[2]).rotate_left(18);
        x[6] ^= x[5].wrapping_add(x[4]).rotate_left(7);
        x[7] ^= x[6].wrapping_add(x[5]).rotate_left(9);
        x[4] ^= x[7].wrapping_add(x[6]).rotate_left(13);
        x[5] ^= x[4].wrapping_add(x[7]).rotate_left(18);
        x[11] ^= x[10].wrapping_add(x[9]).rotate_left(7);
        x[8] ^= x[11].wrapping_add(x[10]).rotate_left(9);
        x[9] ^= x[8].wrapping_add(x[11]).rotate_left(13);
        x[10] ^= x[9].wrapping_add(x[8]).rotate_left(18);
        x[12] ^= x[15].wrapping_add(x[14]).rotate_left(7);
        x[13] ^= x[12].wrapping_add(x[15]).rotate_left(9);
        x[14] ^= x[13].wrapping_add(x[12]).rotate_left(13);
        x[15] ^= x[14].wrapping_add(x[13]).rotate_left(18);
    }
    for (a, c) in b.iter_mut().zip(x) {
        *a = a.wrapping_add(c);
    }
}

fn block_mix(b: &[u32], r: usize) -> Vec<u32> {
    let mut x = [0u32; 16];
    x.copy_from_slice(&b[(2 * r - 1) * 16..2 * r * 16]);
    let mut y = vec![0u32; 32 * r];
    for i in 0..2 * r {
        for (a, c) in x.iter_mut().zip(&b[i * 16..(i + 1) * 16]) {
            *a ^= c;
        }
        salsa8(&mut x);
        let debut = if i % 2 == 0 { (i / 2) * 16 } else { (r + i / 2) * 16 };
        y[debut..debut + 16].copy_from_slice(&x);
    }
    y
}

fn ro_mix(b: &mut [u8], n: usize, r: usize) {
    let mut x: Vec<u32> = b.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let mut v: Vec<Vec<u32>> = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(x.clone());
        x = block_mix(&x, r);
    }
    for _ in 0..n {
        let j = (x[(2 * r - 1) * 16] as usize) & (n - 1);
        for (a, c) in x.iter_mut().zip(&v[j]) {
            *a ^= c;
        }
        x = block_mix(&x, r);
    }
    for (c, w) in b.chunks_mut(4).zip(&x) {
        c.copy_from_slice(&w.to_le_bytes());
    }
}

/// `crypto.scrypt(mdp, sel, longueur, { N, r, p, maxmem: 2**26 })`. Paramètres refusés comme Node : N puissance de 2 supérieure à 1, r et p positifs, mémoire bornée.
pub fn scrypt(mdp: &[u8], sel: &[u8], n: u64, r: u64, p: u64, longueur: usize) -> Result<Vec<u8>, String> {
    if n < 2 || !n.is_power_of_two() || r == 0 || p == 0 || r.saturating_mul(p) >= 1 << 30 {
        return Err("Invalid scrypt params".into());
    }
    if 128u64.saturating_mul(r).saturating_mul(n.saturating_add(p).saturating_add(2)) > 1 << 26 {
        return Err("Invalid scrypt params: memory limit exceeded".into());
    }
    let (n, r, p) = (n as usize, r as usize, p as usize);
    let mut b = pbkdf2_sha256(mdp, sel, 1, p * 128 * r);
    for bloc in b.chunks_mut(128 * r) {
        ro_mix(bloc, n, r);
    }
    Ok(pbkdf2_sha256(mdp, &b, 1, longueur))
}

fn hex(o: &[u8]) -> String {
    o.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_aller_retour() {
        assert_eq!(b64u(b"\xfb\xff\xfe"), "-__-");
        assert_eq!(b64u(b"f"), "Zg");
        assert_eq!(b64u_decode("-__-"), Some(b"\xfb\xff\xfe".to_vec()));
        assert_eq!(b64u_decode("Zg"), Some(b"f".to_vec()));
        assert_eq!(b64u_decode("Z g"), None);
        let v: Vec<u8> = (0..=255).collect();
        assert_eq!(b64u_decode(&b64u(&v)), Some(v));
    }

    #[test]
    fn hmac_rfc4231() {
        assert_eq!(hex(&hmac_sha256(&[0x0b; 20], b"Hi There")), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        assert_eq!(hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // Clé plus longue qu'un bloc : RFC 4231, cas 6.
        assert_eq!(hex(&hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn pbkdf2_et_scrypt_rfc7914() {
        assert_eq!(hex(&pbkdf2_sha256(b"passwd", b"salt", 1, 64)), "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783");
        assert_eq!(
            hex(&scrypt(b"", b"", 16, 1, 1, 64).unwrap_or_default()),
            "77d6576238657b203b19ca42c18a0497f16b4844e3074ae8dfdffa3fede21442fcd0069ded0948f8326a753a0fc81f17e8d3e0fb2e0d3628cf35e20c38d18906"
        );
        assert_eq!(
            hex(&scrypt(b"password", b"NaCl", 1024, 8, 16, 64).unwrap_or_default()),
            "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640"
        );
        assert!(scrypt(b"", b"", 15, 1, 1, 8).is_err() && scrypt(b"", b"", 1, 1, 1, 8).is_err() && scrypt(b"", b"", 1 << 17, 8, 1, 8).is_err());
    }

    #[test]
    fn comparaison_et_hasard() {
        assert!(egaux_temps_constant(b"abc", b"abc") && !egaux_temps_constant(b"abc", b"abd") && !egaux_temps_constant(b"abc", b"ab"));
        let (a, b) = (hasard(32).unwrap_or_default(), hasard(32).unwrap_or_default());
        assert!(a.len() == 32 && a != b);
    }
}
