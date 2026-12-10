fn main() {
    // 只替换图标时，也要重新嵌入 Windows 资源。
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
