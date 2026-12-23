fn main() {
    rde_ui::compile("ui/lock.slint");
    println!("cargo::rustc-link-lib=pam");
}
