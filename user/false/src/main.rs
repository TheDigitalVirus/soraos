//! false: does nothing, unsuccessfully (exit status 1).

#![no_std]
#![no_main]

sora_rt::entry!(main);

fn main() -> i32 {
    1
}
