fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(zos_bootstrap::cli_main(args));
}
