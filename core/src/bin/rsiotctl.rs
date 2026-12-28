fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = rsiot_desktop_core::run_cli(&args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
