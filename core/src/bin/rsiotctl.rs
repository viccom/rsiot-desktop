fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match rsiot_desktop_core::run_cli(&args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            error.code
        }
    };
    std::process::exit(code);
}
