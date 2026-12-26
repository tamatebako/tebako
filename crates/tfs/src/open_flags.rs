//! Explicit open-flag translation at the VFS boundary (spec 11 §3).
//!
//! Callers reach the VFS through their own platform C ABI: POSIX/POSIX-ish
//! `open(2)` constants on the native targets, wasi-libc's renumbered
//! constants on `wasm32-wasip1`. The two disagree in the one place the VFS
//! reads a flag word: the access mode. POSIX spells `O_RDONLY` as literal
//! zero and masks with `O_ACCMODE = 3`; wasi-libc spells `O_RDONLY` as
//! `0x04000000` and masks with `O_ACCMODE = 0x1e000000` (the spike's
//! measured `0x4000000` / `0x1e000000` pair). Code that equates a raw zero
//! flag word with "open for reading" therefore misclassifies every WASI
//! call — and a masked comparison using the wrong ABI's constants
//! misclassifies an access mode as a write on a read-only mount.
//!
//! The translation is therefore explicit and ABI-parameterized: the VFS
//! asks [`translate_caller`] for the access mode and the no-follow bit,
//! never comparing raw bits against the target's libc constants ad hoc.
//! [`translate`] takes the ABI as a value so the WASI mapping stays
//! host-testable on native targets, where no wasi-libc exists to compile
//! against.

/// The caller's open-flag ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagAbi {
    /// POSIX (and the POSIX-shaped Windows CRT): `O_RDONLY = 0`,
    /// `O_ACCMODE = 3`.
    Posix,
    /// wasi-libc (preview1): `O_RDONLY = 0x04000000`,
    /// `O_ACCMODE = 0x1e000000`, `O_NOFOLLOW = 0x01000000`.
    Wasi,
}

/// The caller-ABI access mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAccess {
    /// Read-only (`O_RDONLY`).
    ReadOnly,
    /// Any write-capable mode (`O_WRONLY`, `O_RDWR`, or an unrecognized
    /// access mode — fail closed toward the write gate).
    Write,
}

/// The normalized form of an `open(2)` flag word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NormalizedOpenFlags {
    /// The access mode the call requests.
    pub access: OpenAccess,
    /// True when the call carries the ABI's `O_NOFOLLOW`.
    pub nofollow: bool,
}

impl NormalizedOpenFlags {
    /// True for a read-only open.
    pub const fn is_read_only(self) -> bool {
        matches!(self.access, OpenAccess::ReadOnly)
    }
}

/// wasi-libc's preview1 `O_RDONLY` (libc's wasi module carries the same
/// value; spelled out so the translation does not depend on the target's
/// libc crate having a wasi arm, and so native tests can pin it).
pub const WASI_O_RDONLY: i32 = 0x0400_0000;
/// wasi-libc's preview1 access-mode mask (`O_EXEC | O_RDWR | O_SEARCH`).
pub const WASI_O_ACCMODE: i32 = 0x1e00_0000;
/// wasi-libc's preview1 `O_NOFOLLOW`.
pub const WASI_O_NOFOLLOW: i32 = 0x0100_0000;

#[cfg(unix)]
const POSIX_O_RDONLY: i32 = libc::O_RDONLY;
#[cfg(unix)]
const POSIX_O_ACCMODE: i32 = libc::O_ACCMODE;
#[cfg(unix)]
const POSIX_O_NOFOLLOW: i32 = libc::O_NOFOLLOW;

#[cfg(windows)]
const POSIX_O_RDONLY: i32 = libc::O_RDONLY;
#[cfg(windows)]
const POSIX_O_ACCMODE: i32 = libc::O_RDONLY | libc::O_WRONLY | libc::O_RDWR;
#[cfg(windows)]
const POSIX_O_NOFOLLOW: i32 = 0;

// On wasi the caller ABI is `FlagAbi::Wasi`; the POSIX constants stay
// defined (and unused) so the ABI-parameterized translator compiles
// uniformly. They are the POSIX-mandated numerical spellings.
#[cfg(target_os = "wasi")]
const POSIX_O_RDONLY: i32 = 0;
#[cfg(target_os = "wasi")]
const POSIX_O_ACCMODE: i32 = 3;
#[cfg(target_os = "wasi")]
const POSIX_O_NOFOLLOW: i32 = 0;

/// The ABI of the compile target (the ABI its callers speak): wasi-libc on
/// `wasm32-wasip1`, the native platform's `open(2)` everywhere else.
#[cfg(target_os = "wasi")]
pub const CALLER_ABI: FlagAbi = FlagAbi::Wasi;
/// The ABI of the compile target (the ABI its callers speak).
#[cfg(not(target_os = "wasi"))]
pub const CALLER_ABI: FlagAbi = FlagAbi::Posix;

/// Translate a flag word from `abi` into the VFS's normalized form.
pub const fn translate(abi: FlagAbi, flags: i32) -> NormalizedOpenFlags {
    let (rdonly, accmode, nofollow) = match abi {
        FlagAbi::Posix => (POSIX_O_RDONLY, POSIX_O_ACCMODE, POSIX_O_NOFOLLOW),
        FlagAbi::Wasi => (WASI_O_RDONLY, WASI_O_ACCMODE, WASI_O_NOFOLLOW),
    };
    NormalizedOpenFlags {
        access: if (flags & accmode) == rdonly {
            OpenAccess::ReadOnly
        } else {
            OpenAccess::Write
        },
        nofollow: (flags & nofollow) != 0,
    }
}

/// Translate a flag word from the compile target's caller ABI.
pub const fn translate_caller(flags: i32) -> NormalizedOpenFlags {
    translate(CALLER_ABI, flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_access_modes_translate() {
        let ro = translate(FlagAbi::Posix, 0);
        assert!(ro.is_read_only());
        assert!(!ro.nofollow);
        let wo = translate(FlagAbi::Posix, 1);
        assert_eq!(wo.access, OpenAccess::Write);
        let rw = translate(FlagAbi::Posix, 2);
        assert_eq!(rw.access, OpenAccess::Write);
    }

    #[test]
    fn wasi_access_modes_translate_explicitly() {
        // The spike's measured wasi-libc numbers: O_RDONLY is NOT zero.
        assert_eq!(WASI_O_RDONLY, 0x400_0000);
        assert_eq!(WASI_O_ACCMODE, 0x1e00_0000);
        assert_eq!(WASI_O_NOFOLLOW, 0x0100_0000);

        let ro = translate(FlagAbi::Wasi, WASI_O_RDONLY);
        assert!(ro.is_read_only());
        assert!(!ro.nofollow);

        // Literal zero is not "open for reading" under WASI: it is
        // classified as write-capable (the misclassification the explicit
        // translation exists to prevent).
        let zero = translate(FlagAbi::Wasi, 0);
        assert_eq!(zero.access, OpenAccess::Write);

        // O_WRONLY = 0x10000000, O_RDWR = 0x14000000.
        assert_eq!(
            translate(FlagAbi::Wasi, 0x1000_0000).access,
            OpenAccess::Write
        );
        assert_eq!(
            translate(FlagAbi::Wasi, 0x1400_0000).access,
            OpenAccess::Write
        );

        // O_NOFOLLOW rides its own bit; the read-only answer survives it.
        let nofollow = translate(FlagAbi::Wasi, WASI_O_RDONLY | WASI_O_NOFOLLOW);
        assert!(nofollow.is_read_only());
        assert!(nofollow.nofollow);
    }

    #[test]
    fn wasi_and_posix_flag_words_do_not_share_numbers() {
        // The same raw word means different things under the two ABIs:
        // wasi-libc's O_WRONLY (0x10000000) has its low access-mode bits
        // clear, so a POSIX mask reads it as O_RDONLY (0) — the write is
        // misclassified as a read.
        assert_eq!(
            translate(FlagAbi::Wasi, 0x1000_0000).access,
            OpenAccess::Write
        );
        assert!(translate(FlagAbi::Posix, 0x1000_0000).is_read_only());
        // POSIX's O_RDONLY (0) is not wasi's; literal zero is a write
        // proposal under WASI.
        assert!(translate(FlagAbi::Posix, 0).is_read_only());
        assert!(!translate(FlagAbi::Wasi, 0).is_read_only());
    }

    #[test]
    fn caller_abi_follows_the_compile_target() {
        #[cfg(target_os = "wasi")]
        assert_eq!(CALLER_ABI, FlagAbi::Wasi);
        #[cfg(not(target_os = "wasi"))]
        assert_eq!(CALLER_ABI, FlagAbi::Posix);
    }
}
