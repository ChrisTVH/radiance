use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=RADIANCE_BUILD_VERSION");
    let version = match env::var("RADIANCE_BUILD_VERSION") {
        Ok(version) if valid_release(&version) => version,
        Ok(_) => panic!("RADIANCE_BUILD_VERSION must be a YY.M.N release version"),
        Err(env::VarError::NotPresent) => String::from("dev"),
        Err(error) => panic!("cannot read RADIANCE_BUILD_VERSION: {error}"),
    };
    println!("cargo:rustc-env=RADIANCE_EMBEDDED_VERSION={version}");
}

fn valid_release(value: &str) -> bool {
    let mut parts = value.split('.');
    let (Some(year), Some(month), Some(count), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    year.len() == 2
        && year.bytes().all(|byte| byte.is_ascii_digit())
        && (1..=12).any(|value| month == value.to_string())
        && !count.is_empty()
        && !count.starts_with('0')
        && count.bytes().all(|byte| byte.is_ascii_digit())
}
