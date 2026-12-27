Name:           radiance-download-manager
Version:        %{radiance_version}
Release:        1%{?dist}
Summary:        Download manager with an integrated browser
License:        Apache-2.0 AND MIT AND CC-BY-SA-3.0 AND MPL-2.0
URL:            https://github.com/ChrisTVH/radiance
Source0:        radiance-stage.tar.gz
ExclusiveArch:  x86_64 aarch64

BuildRequires:  desktop-file-utils
Requires:       gtk4 >= 4.10
Requires:       webkitgtk6.0 >= 2.40
Requires:       xdg-dbus-proxy
Requires:       bubblewrap
Requires:       dbus-daemon
Requires:       at-spi2-core
Requires:       ca-certificates
Requires:       libwayland-client
Requires:       libwayland-cursor
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       xkeyboard-config
Requires:       libX11
Requires:       libXcursor
Requires:       libXrandr
Requires:       libXi
Requires:       libxcb
Requires:       dejavu-sans-fonts
Requires:       fuse3
Recommends:     libsecret
Recommends:     libnotify
Recommends:     xkbcomp
Recommends:     xdg-desktop-portal
Recommends:     libglvnd-egl
Recommends:     libglvnd-gles
Recommends:     mesa-libgbm
Recommends:     vulkan-loader
AutoReqProv:    yes

# This spec packages the previously built and verified release artifacts.
# Do not strip, rewrite or separate build IDs from the verified executables.
%global debug_package %{nil}
%global _build_id_links none
%global __os_install_post %{nil}

%description
Radiance manages downloads and includes an on-demand integrated web browser.

%prep
%setup -q -n radiance-stage

%build
# The staged release was built by the native release builder.

%install
install -d %{buildroot}%{_libexecdir}/radiance
install -m 0755 bin/radiance bin/radiance-browser-host bin/radiance-gocryptfs %{buildroot}%{_libexecdir}/radiance/
cp -a bin/radiance-gocryptfs-licenses %{buildroot}%{_libexecdir}/radiance/
install -d %{buildroot}%{_bindir}
ln -s ../libexec/radiance/radiance %{buildroot}%{_bindir}/radiance
install -D -m 0644 radiance.desktop %{buildroot}%{_datadir}/applications/radiance.desktop
install -D -m 0644 radiance.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/radiance.svg
desktop-file-validate %{buildroot}%{_datadir}/applications/radiance.desktop

%files
%license LICENSE NOTICE
%{_bindir}/radiance
%dir %{_libexecdir}/radiance
%{_libexecdir}/radiance/radiance
%{_libexecdir}/radiance/radiance-browser-host
%{_libexecdir}/radiance/radiance-gocryptfs
%license %{_libexecdir}/radiance/radiance-gocryptfs-licenses
%{_datadir}/applications/radiance.desktop
%{_datadir}/icons/hicolor/scalable/apps/radiance.svg
