use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};


// THis shit was create just by AI. I will rewrite it someday, maybe




pub struct SplitWriter {
    base_path: PathBuf,
    part: u32,
    current_size: u64,
    file: File,
    max_size:u64
}

impl SplitWriter {
    pub fn new(base_path: impl AsRef<Path>) -> io::Result<Self> {
        let base_path = base_path.as_ref().to_path_buf();
        let file = File::create(part_path(&base_path, 1))?;

        Ok(Self {
            base_path,
            part: 1,
            current_size: 0,
            file,
            max_size: 50 * 1024 * 1024 //50MB
        })
    }
    pub fn max_size(mut self,size:u64)-> Self{
        self.max_size=size;
        self
    }
    pub fn next_part(&mut self) -> io::Result<()> {
        self.file.flush()?;
        self.part += 1;
        self.current_size = 0;
        self.file = File::create(part_path(&self.base_path, self.part))?;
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
            if self.current_size == self.max_size {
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