//! QUASAR Terminal integration for Troy Disk Auditor across all 6 protocols
//! (`Local`, `SSH`, `SFTP`, `FTP/FTPS`, `S3`, `SMB`) plus cross-protocol transfers
//! and 6-language localization.

pub mod destination_picker;
pub mod ftp;
pub mod local_smb;
pub mod s3;
pub mod ssh_sftp;
pub mod strings;
pub mod transfer;
pub mod types;
pub mod window;
