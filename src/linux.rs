pub(crate) mod config;
pub(crate) mod desktop;
pub(crate) mod install;
pub(crate) mod staging;

pub(crate) const LINUX_PACKAGE: crate::formats::Capability =
    crate::formats::Capability::new("linux-package");
