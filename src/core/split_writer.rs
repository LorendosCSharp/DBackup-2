use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct SplitWriter {
    output_path: PathBuf,
    part: u32,
    current_size: u64,
    file: File,
    max_size: u64,
}

impl SplitWriter {
    pub fn new(
        _input_path: impl AsRef<Path>,
        output_path: impl AsRef<Path>,
        max_size: u64,
    ) -> io::Result<Self> {
        if max_size == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "part size must be greater than zero",
            ));
        }

        let output_path = output_path.as_ref().to_path_buf();

        // Ensure the output directory exists.
        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent)?;
            if let Some(file_name) = output_path.file_name() {
                let part_prefix = format!("{}.part", file_name.to_string_lossy());
                for entry in std::fs::read_dir(parent)? {
                    let entry = entry?;
                    let entry_name = entry.file_name();
                    let entry_name = entry_name.to_string_lossy();
                    if entry_name.strip_prefix(&part_prefix).is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                    }) {
                        std::fs::remove_file(entry.path())?;
                    }
                }
            }
        }

        let file = File::create(part_path(&output_path, 1))?;

        Ok(Self {
            output_path,
            part: 1,
            current_size: 0,
            file,
            max_size,
        })
    }

    fn next_part(&mut self) -> io::Result<()> {
        self.file.flush()?;

        self.part += 1;
        self.current_size = 0;

        self.file = File::create(part_path(&self.output_path, self.part))?;

        Ok(())
    }
}

fn part_path(base: &Path, part: u32) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(format!(".part{part:03}"));
    PathBuf::from(name)
}

impl Write for SplitWriter {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let original_len = buf.len();

        while !buf.is_empty() {
            if self.current_size >= self.max_size {
                self.next_part()?;
            }

            let available = (self.max_size - self.current_size) as usize;
            let len = buf.len().min(available);

            self.file.write_all(&buf[..len])?;

            self.current_size += len as u64;
            buf = buf.split_at(len).1;
        }

        Ok(original_len)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn rejects_zero_part_size_before_creating_output() {
        let output_path = std::env::temp_dir()
            .join(format!("dbackup-split-zero-{}", uuid::Uuid::new_v4()))
            .join("archive");
        let error = match SplitWriter::new("input", &output_path, 0) {
            Ok(_) => panic!("zero part size should fail"),
            Err(error) => error,
        };

        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(!output_path.with_file_name("archive.part001").exists());
    }

    #[test]
    fn writes_across_numbered_parts_and_removes_stale_parts() {
        let parent = std::env::temp_dir().join(format!("dbackup-split-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&parent).unwrap();
        let output_path = parent.join("archive");
        fs::write(parent.join("archive.part001"), b"old").unwrap();
        fs::write(parent.join("archive.part002"), b"stale").unwrap();
        fs::write(parent.join("archive.part-not-numbered"), b"keep").unwrap();

        let mut writer = SplitWriter::new("input", &output_path, 4).unwrap();
        writer.write_all(b"abcdefghij").unwrap();
        drop(writer);

        assert_eq!(fs::read(parent.join("archive.part001")).unwrap(), b"abcd");
        assert_eq!(fs::read(parent.join("archive.part002")).unwrap(), b"efgh");
        assert_eq!(fs::read(parent.join("archive.part003")).unwrap(), b"ij");
        assert!(!parent.join("archive.part004").exists());
        assert!(parent.join("archive.part-not-numbered").exists());
        fs::remove_dir_all(parent).unwrap();
    }
}
