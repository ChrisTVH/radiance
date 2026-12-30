# Browser storage and recovery

## System keyring

The integrated browser requires an unlocked Secret Service-compatible keyring
with a default collection, including for temporary browsing. A missing keyring
does not prevent ordinary HTTP downloads.

Persistent browser profiles and encrypted native download spools also require
FUSE 3. See [runtime requirements](runtime-requirements.md).

Radiance supports authorization prompts from providers such as KeePassXC.
Enable [Secret Service integration](https://keepassxc.org/docs/KeePassXC_UserGuide)
in KeePassXC and expose a dedicated group from an unlocked database. Installing
a browser extension alone does not provide the system keyring.

Keep independent encryption credentials, including older generic labels.
Do not merge or delete entries because their names look similar. Different
identifiers and scopes can protect different data. Ordinary-only scheduling
does not require the keyring; retain original keys for protected scheduled
transfers.

## Browser profiles and file selections

Persistent profiles store browsing data separately and encrypt it at rest.
They retain up to 256 accepted file selections, recording filename and
selection time rather than file contents, local paths, websites or verified
network uploads. Temporary profiles do not retain this history.

Close the browser and open **Settings → Browser → Profiles → Upload
selections** to inspect or clear a profile's selection history. Clearing
history does not delete local files.

## Recovering encrypted browsing storage

If the original encryption key is missing, retain the existing data and
restore the key. Alternatively, explicitly reset browsing storage in
**Settings → Browser → Profiles**. Resetting starts a fresh encrypted
generation and preserves the prior browsing data separately. It does not
erase downloads, history or scheduled transfers. Older encrypted data
may still require its original key.

Files saved to your download destination are ordinary files, not
automatically encrypted. Filtering and encrypted browser storage do not
guarantee anonymity or the safety of downloaded files.
