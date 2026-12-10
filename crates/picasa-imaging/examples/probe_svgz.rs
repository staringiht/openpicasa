fn main() {
    let p = std::env::args().nth(1).unwrap();
    println!("probe={:?}", picasa_imaging::probe_dimensions(std::path::Path::new(&p)));
    match picasa_imaging::decode(std::path::Path::new(&p)) {
        Ok(img) => println!("decode ok {}x{}", img.width(), img.height()),
        Err(e) => println!("decode err: {e}"),
    }
}
