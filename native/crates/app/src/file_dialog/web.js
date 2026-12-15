// The browser's file picker: `onFile(path, bytes)` per picked file, then `onFile(undefined, empty)` once, also when cancelled.
export function pick(multiple, folders, onFile) {
    const input = document.createElement('input');
    input.type = 'file';
    // Every type: without it iOS offers only the types it takes for documents.
    input.accept = '*/*';
    input.multiple = multiple || folders;
    // Browsers without folder picking (iOS) ignore this and pick files.
    input.webkitdirectory = folders;
    input.style.display = 'none';
    // Safari only opens the picker of an input that is in the document.
    document.body.appendChild(input);
    const finish = () => {
        input.remove();
        onFile(undefined, new Uint8Array());
    };
    input.addEventListener('cancel', finish);
    input.addEventListener('change', async () => {
        for (const file of input.files) {
            onFile(file.webkitRelativePath || file.name, new Uint8Array(await file.arrayBuffer()));
        }
        finish();
    });
    input.click();
}

// The name to save under, `undefined` when cancelled.
export function ask(message, suggestion) {
    return window.prompt(message, suggestion) ?? undefined;
}
