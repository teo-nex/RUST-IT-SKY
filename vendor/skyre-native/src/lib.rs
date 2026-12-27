// Adapted library root for selected SkyRe modules. See NOTICE.md.
pub mod image;
pub mod decode;
pub mod language;
mod elf;
type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;
