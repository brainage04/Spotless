use std::collections::HashMap;

fn main() {
    let Some(root) = std::env::args_os().nth(1) else {
        eprintln!("usage: scan <library root>");
        std::process::exit(2);
    };
    for track in tunemesh_core::library::scan(root.as_ref(), &HashMap::new()) {
        println!("{}", track.path);
    }
}
