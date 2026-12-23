// 在 Windows 上把應用程式圖示內嵌進 exe，檔案總管與工作列才會顯示它。
// 圖示由 assets/make_icon.py 產生。
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    println!("cargo:rerun-if-changed=assets/Info.plist");

    // 沒有打包成 .app 時，macOS 從執行檔裡的 Info.plist 得知可以使用系統語言，
    // 「下載項目」等系統資料夾才會顯示中文名稱。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").expect("cargo 一定會設定");
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{folder}/assets/Info.plist"
        );
    }

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "mfm");
        res.set("FileDescription", "mfm");
        res.compile().expect("內嵌 Windows 資源（圖示）失敗");
    }
}
