(() => {
    if (location.origin !== __EFBX_LOCAL_ORIGIN__) return;
    const page = location.pathname.toLowerCase();
    const kinds = /^\/settingsapp(?:\/(?:main\.html)?)?$/.test(page)
        ? ['profile', 'background']
        : /^\/logbook(?:\/(?:main\.html)?)?$/.test(page) ? ['volanta'] : [];
    if (!kinds.length) return;

    window.efbxPickUploadFile = async function (kind) {
        if (!kinds.includes(kind)) throw new Error('File picker unavailable.');
        if (navigator.userActivation?.isActive === false)
            throw new Error('Click the browse button to open the file picker.');
        const response = await fetch('/efbx/desktop/upload-picker', {
            method: 'POST',
            mode: 'same-origin',
            redirect: 'error',
            cache: 'no-store',
            headers: {
                'X-EFBX-Picker-Key': '__EFBX_PICKER_KEY__',
                'X-EFBX-Picker-Kind': kind
            }
        });
        if (response.status === 204) return null;
        if (!response.ok) {
            const result = await response.json().catch(() => null);
            throw new Error(result?.error || 'Unable to open the Windows file picker.');
        }
        const name = decodeURIComponent(response.headers.get('X-EFBX-File-Name'));
        const data = await response.blob();
        return new File([data], name, { type: data.type });
    };
})();
