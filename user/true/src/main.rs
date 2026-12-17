//! true: does nothing, successfully (exit status 0).

#![no_std]
#![no_main]

sora_rt::entry!(main);

fn main() -> i32 {
    0
}
