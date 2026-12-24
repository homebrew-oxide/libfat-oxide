// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

use core::fmt;

use crate::DeviceError;

/// The result of file system functions.
pub type Result<T = (), E = Error> = core::result::Result<T, E>;

/// Why a function of the file system failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The device could not read or write.
    Device,
    /// The device has no FAT file system, or one that nothing can read.
    NoFileSystem,
    /// The data on the device contradicts itself.
    Corrupted,
    /// There is no such file or directory.
    NotFound,
    /// There is a file or directory with this name.
    AlreadyExists,
    /// A directory is needed here.
    NotADirectory,
    /// A file is needed here.
    IsADirectory,
    /// Only empty directories can be removed.
    DirectoryNotEmpty,
    /// The name is empty, too long or has characters that FAT does not allow.
    InvalidName,
    /// The arguments make no sense, for example a new name for the root directory.
    InvalidInput,
    /// The volume or a directory is full.
    NoSpace,
    /// Files cannot have more than 4 GiB minus one byte.
    TooLarge,
    /// The volume or the file cannot be changed.
    ReadOnly,
    /// The file is not open for this operation.
    WrongMode,
    /// The file or directory is open, or it is the current directory.
    InUse,
    /// There is no volume with this name.
    NoVolume,
    /// A rename from one volume to another.
    CrossesVolumes,
    /// There is not enough memory for the cache.
    NoMemory,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Device => "the device failed",
            Self::NoFileSystem => "no FAT file system",
            Self::Corrupted => "the file system is damaged",
            Self::NotFound => "no such file or directory",
            Self::AlreadyExists => "the file or directory exists already",
            Self::NotADirectory => "not a directory",
            Self::IsADirectory => "is a directory",
            Self::DirectoryNotEmpty => "the directory is not empty",
            Self::InvalidName => "the name is not allowed",
            Self::InvalidInput => "invalid argument",
            Self::NoSpace => "no space left",
            Self::TooLarge => "the file would be too large",
            Self::ReadOnly => "read-only file or volume",
            Self::WrongMode => "the file is not open for this operation",
            Self::InUse => "the file or directory is in use",
            Self::NoVolume => "no such volume",
            Self::CrossesVolumes => "the paths are on different volumes",
            Self::NoMemory => "not enough memory",
        })
    }
}

impl core::error::Error for Error {}

impl From<DeviceError> for Error {
    fn from(_: DeviceError) -> Self {
        Self::Device
    }
}
