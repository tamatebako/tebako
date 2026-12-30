//! The trusted key set a detached-signature verification runs against:
//! transferable public keys (primary + subkeys + binding signatures)
//! parsed from binary OpenPGP keyring bytes.

use super::packet::{
    parse_packets, PublicKey, Signature, TAG_PUBLIC_KEY, TAG_PUBLIC_SUBKEY, TAG_SIGNATURE,
};
use super::PgpError;

/// One key (primary or subkey) in the set.
#[derive(Debug, Clone)]
pub struct KeyRecord {
    /// The key packet.
    pub key: PublicKey,
    /// True for a primary key (tag 6) or a standalone subkey packet
    /// (an "instrument" export with no primary — the packet itself is
    /// the trusted anchor).
    pub is_primary: bool,
    /// The primary key this subkey hangs off (None for standalone).
    pub primary: Option<PublicKey>,
    pub primary_keyid: [u8; 8],
    /// The subkey binding signature (type 0x18), when present.
    pub binding: Option<Signature>,
}

/// A parsed set of trusted keys.
#[derive(Debug, Clone, Default)]
pub struct KeySet {
    pub records: Vec<KeyRecord>,
}

impl KeySet {
    /// Parse concatenated transferable public key blocks (binary packets).
    pub fn from_binary(keyring: &[u8]) -> Result<Self, PgpError> {
        let packets = parse_packets(keyring)?;
        let mut records: Vec<KeyRecord> = Vec::new();
        let mut primary: Option<PublicKey> = None;
        let mut subkey_pending: Option<usize> = None;
        for packet in packets {
            match packet.tag {
                TAG_PUBLIC_KEY => {
                    let key = PublicKey::parse(TAG_PUBLIC_KEY, &packet.body)?;
                    let id = key.keyid();
                    primary = Some(key.clone());
                    subkey_pending = None;
                    records.push(KeyRecord {
                        key,
                        is_primary: true,
                        primary: None,
                        primary_keyid: id,
                        binding: None,
                    });
                }
                TAG_PUBLIC_SUBKEY => {
                    let key = PublicKey::parse(TAG_PUBLIC_SUBKEY, &packet.body)?;
                    let (is_primary, primary_key, primary_keyid) = match &primary {
                        Some(p) => (false, Some(p.clone()), p.keyid()),
                        None => (true, None, key.keyid()),
                    };
                    records.push(KeyRecord {
                        key,
                        is_primary,
                        primary: primary_key,
                        primary_keyid,
                        binding: None,
                    });
                    subkey_pending = Some(records.len() - 1);
                }
                TAG_SIGNATURE => {
                    if let Some(idx) = subkey_pending {
                        let sig = Signature::parse(&packet.body)?;
                        if sig.sig_type == 0x18 && records[idx].binding.is_none() {
                            records[idx].binding = Some(sig);
                            subkey_pending = None;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(KeySet { records })
    }

    pub fn find_by_fingerprint(&self, fingerprint: &[u8]) -> Option<&KeyRecord> {
        self.records
            .iter()
            .find(|r| r.key.fingerprint().as_slice() == fingerprint)
    }

    pub fn find_by_keyid(&self, keyid: &[u8; 8]) -> Option<&KeyRecord> {
        self.records.iter().find(|r| &r.key.keyid() == keyid)
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}
