async function loadRelease() {
  if (!['https:', 'http:'].includes(window.location.protocol)) return;

  try {
    const response = await fetch('/version/version.json', {
      cache: 'no-cache',
      credentials: 'omit',
      redirect: 'error',
      signal: AbortSignal.timeout(8000),
    });
    if (response.status !== 200) return;

    const { version, installerPath } = await response.json();
    const stableVersion = /^(0|[1-9][0-9]{0,19})\.(0|[1-9][0-9]{0,19})\.(0|[1-9][0-9]{0,19})$/;
    if (typeof version !== 'string' || !stableVersion.test(version)) return;
    if (version.split('.').some(part => BigInt(part) > 18446744073709551615n)) return;

    const setup = `/ReClip_${version}_x64.exe`;
    if (![setup, `/downloads${setup}`, '/ReClip.exe'].includes(installerPath)) return;
    const downloadUrl = new URL(installerPath, window.location.origin).href;
    const isSetup = installerPath === setup;

    for (const link of document.querySelectorAll('a[data-installer]')) {
      link.href = downloadUrl;
    }
    for (const label of document.querySelectorAll('[data-release-version]')) {
      label.textContent = version;
    }
    for (const label of document.querySelectorAll('[data-package-type]')) {
      label.textContent = isSetup ? 'Windows 11 x64 · MSIX installer' : 'Windows x64 · Portable executable';
    }
    const note = document.querySelector('[data-install-note]');
    if (note) note.hidden = !isSetup;
  } catch {
    // Keep the release announced in the initial HTML.
  }
}

void loadRelease();
