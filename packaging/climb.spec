Name:           climb-linux
Version:        0.1.0
Release:        2%{?dist}
Summary:        Offline Linux CPU tuning experiments
License:        GPL-3.0-or-later AND MIT AND Zlib AND Unicode-3.0
URL:            https://github.com/HoltYoung/Climb
Requires:       systemd, polkit, util-linux, glib2, python3, python3-gobject, gtk4 >= 4.12, libadwaita >= 1.5
Requires(post): systemd, /usr/bin/systemd-sysusers
Requires(preun): systemd
%global debug_package %{nil}

%description
Measure reversible CPU preferences on an idle Linux desktop. Compare every
candidate with the original settings. Only confirmed improvements can stay
active for the session. No service is started during installation.

%install
cd "%{project}"
install -Dm755 target/release/climb %{buildroot}%{_bindir}/climb
install -Dm755 target/release/climb-control %{buildroot}%{_libexecdir}/climb-control
install -Dm755 desktop/climb-desktop %{buildroot}%{_bindir}/climb-desktop
install -Dm644 packaging/climb-lab.service %{buildroot}%{_unitdir}/climb-lab.service
install -Dm644 packaging/climb.sysusers %{buildroot}%{_sysusersdir}/climb-lab.conf
install -Dm644 packaging/climb.tmpfiles %{buildroot}%{_tmpfilesdir}/climb-lab.conf
app=io.github.HoltYoung.Climb
install -Dm644 packaging/$app.desktop %{buildroot}%{_datadir}/applications/$app.desktop
install -Dm644 packaging/$app.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/$app.svg
install -Dm644 packaging/$app.policy %{buildroot}%{_datadir}/polkit-1/actions/$app.policy
install -Dm644 LICENSE %{buildroot}%{_licensedir}/%{name}/LICENSE
install -Dm644 target/THIRD-PARTY.txt %{buildroot}%{_licensedir}/%{name}/THIRD-PARTY.txt

%pre
if [ "$1" -gt 1 ] && [ -d /run/systemd/system ]; then
    /usr/bin/systemctl stop climb-lab.service || exit 1
    /usr/bin/climb recover || exit 1
fi

%post
/usr/bin/systemd-sysusers /usr/lib/sysusers.d/climb-lab.conf
/usr/bin/systemd-tmpfiles --create /usr/lib/tmpfiles.d/climb-lab.conf
if [ -d /run/systemd/system ]; then
    /usr/bin/systemctl daemon-reload
fi

%preun
if [ "$1" -eq 0 ] && [ -d /run/systemd/system ]; then
    /usr/bin/systemctl stop climb-lab.service || exit 1
    /usr/bin/climb recover || exit 1
fi

%postun
if [ -d /run/systemd/system ]; then
    /usr/bin/systemctl daemon-reload
fi

%files
%{_bindir}/climb
%{_bindir}/climb-desktop
%{_libexecdir}/climb-control
%{_unitdir}/climb-lab.service
%{_sysusersdir}/climb-lab.conf
%{_tmpfilesdir}/climb-lab.conf
%{_datadir}/applications/io.github.HoltYoung.Climb.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.HoltYoung.Climb.svg
%{_datadir}/polkit-1/actions/io.github.HoltYoung.Climb.policy
%license %{_licensedir}/%{name}/LICENSE
%license %{_licensedir}/%{name}/THIRD-PARTY.txt

%changelog
* Fri Dec 25 2026 HoltYoung <HoltYoung@users.noreply.github.com> - 0.1.0-2
- Initial public Fedora test package
