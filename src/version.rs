pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn commit() -> &'static str {
    option_env!("OCELOT_COMMIT").unwrap_or("unknown")
}

pub fn print() {
    println!("Ocelot {} ({})", VERSION, commit());
}
