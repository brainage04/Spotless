macro_rules! fuzz_pub {
    ($(#[$m:meta])* $kw:ident $($rest:tt)*) => {
        #[cfg(feature = "fuzzing")]
        $(#[$m])* pub $kw $($rest)*
        #[cfg(not(feature = "fuzzing"))]
        $(#[$m])* pub(crate) $kw $($rest)*
    };
}

macro_rules! fuzz_pub_mod {
    ($($name:ident),*) => {
        $(
            #[cfg(feature = "fuzzing")]
            pub mod $name;
            #[cfg(not(feature = "fuzzing"))]
            mod $name;
        )*
    };
}

pub mod config;
pub mod ffshim;
pub mod http;
pub mod job;
pub mod leader;
pub mod proxy;
pub mod rundir;
pub mod selftest;
pub mod signals;
pub mod tools;
fuzz_pub_mod!(child, netguard, spotify, ytdlp);

macro_rules! log {
    ($($arg:tt)*) => { eprintln!($($arg)*) };
}
pub(crate) use log;
