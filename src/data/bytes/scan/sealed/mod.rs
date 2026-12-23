cfg_select! {
    all(target_arch = "aarch64", target_feature = "neon") => {
        #[path = "aarch64.rs"]
        mod backend;
    }
    all(target_arch = "x86_64", target_feature = "sse2") => {
        #[path = "x86_64.rs"]
        mod backend;
    }
    _ => {
        #[path = "scalar.rs"]
        mod backend;
    }
}

pub(super) mod ahead;
pub(super) mod ascii;
mod bottom;
pub(super) mod classes;
pub(super) mod hits;
pub(super) mod stops;
pub(super) mod utf8;
