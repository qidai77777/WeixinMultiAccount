//! 极简 PE 解析：只做 `文件偏移 → RVA` 与 `jmp_offset` 需要的相对偏移计算。

pub struct PeImage {
    sec_start: Vec<usize>,
    sec_end: Vec<usize>,
    sec_va: Vec<usize>,
    size_of_headers: usize,
}

fn le16(b: &[u8], off: usize) -> Option<usize> {
    Some(u16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]) as usize)
}

fn le32(b: &[u8], off: usize) -> Option<usize> {
    Some(u32::from_le_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]) as usize)
}

impl PeImage {
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 0x40 || b[0] != b'M' || b[1] != b'Z' {
            return None;
        }
        let pe_off = le32(b, 0x3C)?;
        if pe_off + 24 > b.len() {
            return None;
        }
        if &b[pe_off..pe_off + 4] != b"PE\0\0" {
            return None;
        }
        let coff = pe_off + 4;
        let num_sections = le16(b, coff + 2)?;
        let opt_size = le16(b, coff + 16)?;
        let opt = coff + 20;
        if num_sections == 0 || num_sections > 96 || opt + 64 > b.len() {
            return None;
        }
        let size_of_headers = le32(b, opt + 60)?;
        let sec_table = opt + opt_size;
        if sec_table + num_sections * 40 > b.len() {
            return None;
        }
        let mut sec_start = Vec::with_capacity(num_sections);
        let mut sec_end = Vec::with_capacity(num_sections);
        let mut sec_va = Vec::with_capacity(num_sections);
        for i in 0..num_sections {
            let s = sec_table + i * 40;
            let va = le32(b, s + 12)?;
            let raw_size = le32(b, s + 16)?;
            let raw_ptr = le32(b, s + 20)?;
            sec_va.push(va);
            sec_start.push(raw_ptr);
            sec_end.push(raw_ptr + raw_size);
        }
        Some(Self {
            sec_start,
            sec_end,
            sec_va,
            size_of_headers,
        })
    }

    pub fn foa_to_rva(&self, foa: usize) -> Option<usize> {
        for i in 0..self.sec_start.len() {
            if foa >= self.sec_start[i] && foa < self.sec_end[i] {
                return Some(foa - self.sec_start[i] + self.sec_va[i]);
            }
        }
        if self.size_of_headers > 0 && foa < self.size_of_headers {
            return Some(foa);
        }
        None
    }

    /// 相对偏移 = 目标 RVA −（补丁位置 RVA + 指令长度）
    pub fn jump_offset(&self, target_foa: usize, patch_foa: usize, instr_len: usize) -> Option<i32> {
        let target_rva = self.foa_to_rva(target_foa)?;
        let patch_rva = self.foa_to_rva(patch_foa)?;
        Some(target_rva as i32 - (patch_rva as i32 + instr_len as i32))
    }
}

pub fn le_i32_bytes(v: i32) -> [u8; 4] {
    v.to_le_bytes()
}
