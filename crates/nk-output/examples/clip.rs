use std::path::PathBuf;
fn main() -> Result<(), String> {
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if paths.is_empty() {
        return Err("복사할 파일 경로 필요".into());
    }
    nk_output::files::copy_files(&paths)
}
