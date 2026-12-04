fn main() {
    let s = include_str!("../guest_timer.wat");
    match wat::parse_str(s) {
        Ok(b) => println!("OK {} bytes", b.len()),
        Err(e) => println!("ERR: {e}"),
    }
}
