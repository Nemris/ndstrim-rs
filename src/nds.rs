//! Structs and methods for working with Nintendo DS(i) ROMs.

#![warn(clippy::pedantic)]

use std::fmt;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::mem;
use std::path::Path;
use std::result;

use bytemuck::{self, Pod, PodCastError, Zeroable};
use crc::{CRC_16_MODBUS, Crc};

/// CRC-16 algorithm in use within headers.
const CRC: Crc<u16> = Crc::<u16>::new(&CRC_16_MODBUS);
/// Size of the NTR half of the header.
const NTR_HEADER_SIZE: usize = 0x15e;
/// CRC-16 of the Nintendo logo in the header.
const LOGO_CRC: u16 = 0xcf56;
/// Size of the RSA cert that enables Download Play.
const RSA_SIZE: u64 = 0x88;
/// Magic to determine whether an RSA cert exists. Found after the ROM data.
const RSA_MAGIC: [u8; 2] = [0x61, 0x63];

type Result<T> = result::Result<T, Error>;

/// A list of errors that may originate in this module.
#[derive(Debug)]
pub enum Error {
    /// An error occurred during I/O operations.
    Io(io::Error),
    /// Deserializing binary data failed.
    Deserialization(PodCastError),
    /// The header in the NDS file is malformed.
    BadHeader,
    /// The NDS file is already trimmed.
    AlreadyTrimmed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Deserialization(e) => write!(f, "{e}"),
            Error::BadHeader => write!(f, "invalid header"),
            Error::AlreadyTrimmed => write!(f, "already trimmed"),
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::Io(error)
    }
}

impl From<PodCastError> for Error {
    fn from(error: PodCastError) -> Self {
        Error::Deserialization(error)
    }
}

/// The header of an NDS file.
#[derive(Debug, Copy, Clone, PartialEq, Pod, Zeroable)]
#[repr(C)]
struct NtrTwlHeader {
    title: [u8; 12],
    gamecode: [u8; 4],
    makercode: [u8; 2],
    unitcode: u8,
    ignored0: [u8; 109],
    ntr_rom_size: u32,
    header_size: u32,
    ignored1: [u8; 56],
    nintendo_logo: [u8; 156],
    nintendo_logo_crc: u16,
    header_crc: u16,
    ignored2: [u8; 32],

    // TWL header half starts here.
    ignored3: [u8; 144],
    ntr_twl_rom_size: u32,
    ignored4: [u8; 3564],
}

impl NtrTwlHeader {
    /// Loads a header from raw bytes and verifies it.
    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let crc = CRC.checksum(&bytes[..NTR_HEADER_SIZE]);
        let header: Self = *bytemuck::try_from_bytes(bytes)?;
        if header.header_crc != crc || !header.is_logo_valid() {
            return Err(Error::BadHeader);
        }

        Ok(header)
    }

    /// Verifies `self`.
    fn is_logo_valid(&self) -> bool {
        CRC.checksum(&self.nintendo_logo) == LOGO_CRC
    }

    /// Checks whether `self` belongs to an NTR-only ROM.
    fn is_ntr_only(&self) -> bool {
        self.unitcode == 0x00
    }
}

/// An NDS ROM.
#[derive(Debug)]
pub struct Rom {
    /// Header of the ROM.
    header: NtrTwlHeader,

    /// Handle to the open ROM file on disk.
    handle: File,
}

impl Rom {
    /// Opens an NDS file for reading and writing.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::PathBuf;
    /// use nds::Rom;
    ///
    /// let path = PathBuf::from("foo.nds");
    /// let rom = Rom::open(&path)?;
    /// ```
    pub fn open(path: &Path) -> Result<Self> {
        let mut handle = File::options().read(true).write(true).open(path)?;
        let header = {
            let mut buf = vec![0; mem::size_of::<NtrTwlHeader>()];
            handle.read_exact(&mut buf)?;
            NtrTwlHeader::from_bytes(&buf)?
        };

        Ok(Self { header, handle })
    }

    /// Copies `self` to `dest`, using a reflink if possible, and trims the result.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::PathBuf;
    /// use nds::Rom;
    ///
    /// let src = PathBuf::from("foo.nds");
    /// let dest = PathBuf::from("bar.nds");
    /// let rom = Rom::open(&src)?;
    ///
    /// rom.trim_with_name(&dest)?;
    /// ```
    pub fn trim_with_name(&mut self, dest: &Path) -> Result<()> {
        if self.is_trimmed()? {
            return Err(Error::AlreadyTrimmed);
        }

        // Copying the whole file first lets Rust try to use reflinks.
        let size = self.size()?;
        self.handle.seek(SeekFrom::Start(0))?;
        let mut out = File::create(dest)?;
        io::copy(&mut self.handle, &mut out)?;
        out.set_len(size)?;
        Ok(())
    }

    /// Trims `self` in-place. This is irreversible.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::PathBuf;
    /// use nds::Rom;
    ///
    /// let path = PathBuf::from("foo.nds");
    /// let rom = Rom::open(&path)?;
    ///
    /// rom.trim()?;
    /// ```
    pub fn trim(&mut self) -> Result<()> {
        if self.is_trimmed()? {
            return Err(Error::AlreadyTrimmed);
        }
        self.handle.seek(SeekFrom::Start(0))?;
        let size = self.size()?;
        self.handle.set_len(size)?;
        Ok(())
    }

    /// Size of the ROM file, i.e. virtual cart's capacity.
    pub fn capacity(&self) -> Result<u64> {
        Ok(self.handle.metadata()?.len())
    }

    /// Effective size of the game data in the ROM.
    pub fn size(&mut self) -> Result<u64> {
        if self.has_cert()? {
            return Ok(u64::from(self.header.ntr_rom_size) + RSA_SIZE);
        }

        if self.header.is_ntr_only() {
            Ok(self.header.ntr_rom_size.into())
        } else {
            Ok(self.header.ntr_twl_rom_size.into())
        }
    }

    /// Returns whether `self` is already trimmed.
    pub fn is_trimmed(&mut self) -> Result<bool> {
        Ok(self.capacity()? <= self.size()?)
    }

    /// Returns whether `self` contains an RSA cert for Download Play.
    ///
    /// This is only relevant in certain NTR ROMs such as Mario Kart DS.
    pub fn has_cert(&mut self) -> Result<bool> {
        if !self.header.is_ntr_only() {
            return Ok(false);
        }
        self.handle.seek(SeekFrom::Start(self.header.ntr_rom_size.into()))?;

        // An EOF here only means the ROM is already trimmed and there's no cert.
        let mut buf = vec![0; 2];
        match self.handle.read_exact(&mut buf) {
            Ok(()) => Ok(buf == RSA_MAGIC),
            Err(e) => match e.kind() {
                ErrorKind::UnexpectedEof => Ok(false),
                _ => Err(e.into())
            }
        }
    }
}
