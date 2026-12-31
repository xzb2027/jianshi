fn main() {
    // 仅把图标与清单资源编进 exe；不再嵌套构建任何 DLL
    embed_resource::compile("assets/resource.rc");
    // embed-resource 在找不到资源编译器时会静默跳过，导致 exe 丢失自定义图标；
    // 这里显式检查产物，避免再产出“默认程序图标”的版本。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = std::env::var("OUT_DIR").expect("缺少 OUT_DIR");
        let produced = ["resource.lib", "libresource.a"]
            .iter()
            .any(|name| std::path::Path::new(&out_dir).join(name).exists());
        if !produced {
            panic!(
                "资源编译失败：未生成 resource.lib/libresource.a（Windows 构建需 rc.exe，Linux 交叉编译需把 llvm-rc 加入 PATH）"
            );
        }
    }
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/resource.rc");
}