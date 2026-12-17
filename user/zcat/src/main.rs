//! zcat: `gzip -dc` (see `gzip`): decompresses files (or the input) to the output.
//! `zcat [-f] [FILE...]`.

#![no_std]
#![no_main]

sora_rt::entry!(main);

fn main() -> i32 {
    gzip::cli::main_decompress(gzip::args::Mode::Zcat)
}
