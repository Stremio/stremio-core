// The worker owns the catalog. The host owns transfer IDs and filesystem access.
// One serial queue orders ID registration, callbacks and package manifest writes.
module.exports = function createDownloads(call, dispatch) {
    const manifestPath = '.assets/manifest.json';
    let ready = false;
    let queue = Promise.resolve();
    const records = new Map();
    const transfers = new Map();
    const assetFiles = new WeakMap();
    const schedule = fn => {
        const result = queue.then(fn);
        queue = result.catch(() => {});
        return result;
    };
    const update = (action, args) => dispatch({
        action: 'Ctx', args: { action: 'Downloads', args: { action, args } },
    }, null, null);
    const readManifest = folder => call('download-read-file', { folder, path: manifestPath, encoding: 'utf8' });
    const write = record => {
        // Absolute paths and playback ports are resolved on this launch.
        const { localFile, version, ...saved } = record;
        return call('download-write-file', { folder: record.folder, path: manifestPath, encoding: 'utf8',
            data: JSON.stringify(saved) });
    };
    const item = record => ({
        id: record.id, provider: record.provider, package: record.package, status: record.status,
        progress: record.total ? 100 * record.received / record.total : 0,
        downloaded: record.received, total: record.total, speed: 0,
        createdAt: record.createdAt, error: record.error,
        fileName: record.fileName, localFile: record.localFile,
        assets: record.assets.map(asset => ({
            key: asset.key, lang: asset.lang, label: asset.label, id: asset.id,
            status: asset.status,
            localFile: assetFiles.get(asset),
        })),
    });
    const publish = (record, meta = false) =>
        update('NativeItem', { download: item(record), meta: meta ? record.meta : null });
    const start = async (record, asset) => {
        const id = await call('download-start', { url: asset ? asset.url : record.source });
        if (asset) asset.transfer = id;
        else record.id = id;
        transfers.set(id, { record, asset });
    };
    const submit = async ({ provider, url, package: snapshot, meta, assets }) => {
        const record = {
            provider, source: url, package: snapshot, meta,
            assets: assets.map(a => ({ ...a, status: 'pending' })),
            createdAt: Date.now(), status: 'running', error: null,
            received: 0, total: 0, localFile: null, fileName: null,
        };
        await start(record);
        record.folder = record.id;
        try {
            await write(record);
        } catch (error) {
            transfers.delete(record.id);
            await call('download-cancel', record.id);
            throw error;
        }
        records.set(record.folder, record);
        publish(record, true);
        for (const asset of record.assets) {
            try { await start(record, asset); }
            catch (_) { asset.status = 'error'; }
            await write(record);
        }
        return record.id;
    };
    const install = async (record, asset, event) => {
        const result = await call('download-install', {
            id: event.id, folder: record.folder, key: asset ? asset.key : 'video',
            filename: event.suggestedFilename,
        });
        if (asset) {
            asset.status = 'finished';
            assetFiles.set(asset, result);
        } else {
            record.error = null;
            record.localFile = result;
            record.fileName = event.suggestedFilename;
            record.status = 'finished';
            record.received = record.total = result.size;
        }
    };
    const onEvent = async event => {
        if (event.event === 'downloadActive') {
            if (!Array.isArray(event.ids)) { ready = false; update('NativeReady', false); return; }
            const active = new Set(event.ids);
            for (const [id, { record, asset }] of transfers) {
                if (active.has(id)) continue;
                if (asset && asset.status === 'pending') asset.status = 'error';
                else if (!asset && ['running', 'paused'].includes(record.status)) record.status = 'canceled';
                else continue;
                await write(record);
                publish(record);
            }
            update('NativeReady', true);
            return;
        }
        if (event.event === 'downloadProgress') {
            const updates = {};
            for (const [id, progress] of Object.entries(event.updates)) {
                const owner = transfers.get(id);
                if (!owner || owner.asset || owner.record.status !== 'running') continue;
                owner.record.received = progress.received;
                owner.record.total = progress.total || 0;
                updates[id] = progress;
            }
            if (Object.keys(updates).length) update('NativeProgress', updates);
            return;
        }
        const owner = transfers.get(event.id);
        if (!owner) return;
        const { record, asset } = owner;
        if (!asset && event.received != null) {
            record.received = event.received;
            record.total = event.total || 0;
        }
        switch (event.event) {
            case 'downloadFileReady':
                // Persist the handoff so recovery can finish a rename interrupted by termination.
                (asset || record).handoff = { id: event.id, suggestedFilename: event.suggestedFilename };
                await write(record);
                try {
                    await install(record, asset, event);
                    delete (asset || record).handoff;
                } catch (error) {
                    if (asset) asset.status = 'error';
                    else { record.status = 'error'; record.error = String(error); }
                }
                break;
            case 'downloadStarted': if (!asset) record.status = 'running'; break;
            case 'downloadPaused': if (!asset) record.status = 'paused'; break;
            case 'downloadCanceled': if (asset) asset.status = 'error'; else record.status = 'canceled'; break;
            case 'downloadFailed':
                if (asset) asset.status = 'error';
                else { record.status = 'error'; record.error = event.error; }
                break;
            default: return;
        }
        await write(record);
        publish(record);
    };
    const open = async (refresh = false) => {
        if (ready && !refresh) return;
        ready = false;
        update('NativeLocation', await call('download-location', null));
        const files = new Map((await call('download-files', null)).map(file => [file.relative, file]));
        const idPattern = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/;
        const folders = await call('download-folders', null);
        // Progress callbacks are kept in memory between manifest writes.
        const previous = new Map(Array.from(records.values(), ({ id, received, total }) => [id, { received, total }]));
        records.clear();
        transfers.clear();
        for (const folder of folders) {
            try {
                const text = await readManifest(folder);
                if (text === null) continue;
                const record = JSON.parse(text);
                if (record.folder !== folder || !idPattern.test(record.id) ||
                    !record.package?.meta || !record.meta || typeof record.source !== 'string' ||
                    !Array.isArray(record.assets) || record.assets.some(asset => typeof asset?.key !== 'string' ||
                        asset.transfer && !idPattern.test(asset.transfer)) ||
                    [record, ...record.assets].some(part => part.handoff &&
                        part.handoff.id !== (part === record ? record.id : part.transfer))) {
                    throw Error('Invalid or unsupported download manifest');
                }
                if (record.status === 'running') Object.assign(record, previous.get(record.id));
                let changed = false;
                record.localFile = record.fileName ? files.get(folder + '/video/' + record.fileName) || null : null;
                if (record.status === 'finished' && !record.localFile) {
                    record.status = 'error'; record.error = 'File missing'; changed = true;
                } else if (record.localFile && record.status === 'error' && record.error === 'File missing') {
                    record.status = 'finished'; record.error = null; changed = true;
                }
                // Let the typed Core action validate the snapshot before registering its transfers.
                publish(record, true);
                previous.delete(record.id);
                records.set(folder, record);
                transfers.set(record.id, { record });
                for (const part of [record, ...record.assets]) {
                    const asset = part === record ? null : part;
                    if (asset && asset.transfer) transfers.set(asset.transfer, { record, asset });
                    if (asset && !asset.transfer && asset.status === 'pending') { asset.status = 'error'; changed = true; }
                    if (part.handoff) await onEvent({ ...part.handoff, event: 'downloadFileReady' });
                    else if (asset && asset.status === 'finished') {
                        const file = files.get(folder + '/.assets/' + asset.key);
                        if (file) assetFiles.set(asset, file);
                        else { asset.status = 'error'; changed = true; }
                    }
                }
                if (changed) await write(record);
                if (changed || record.assets.length) publish(record);
            } catch (error) { console.warn('Could not restore download', folder, String(error)); }
        }
        for (const id of previous.keys()) update('NativeRemove', id);
        await call('download-active', null);
        ready = true;
    };
    const command = async (method, arg) => {
        if (method === 'refresh') {
            await open(true);
            return null;
        }
        if (!ready) throw Error('Native downloads unavailable');
        if (method === 'submit') return submit(arg);
        const owner = transfers.get(arg);
        if (!owner || owner.asset) throw Error('Download unavailable');
        const { record } = owner;
        if (method === 'remove') {
            for (const id of [record.id, ...record.assets.map(a => a.transfer)].filter(Boolean)) {
                if (['running', 'paused'].includes(record.status) && id === record.id ||
                    record.assets.some(a => a.transfer === id && a.status === 'pending')) {
                    await call('download-cancel', id);
                }
            }
            await call('download-remove-package', record.folder);
            records.delete(record.folder);
            for (const asset of record.assets) transfers.delete(asset.transfer);
            transfers.delete(record.id);
            update('NativeRemove', record.id);
        } else if (method === 'pause') {
            await call('download-pause', record.id);
        } else if (method === 'resume' && record.status === 'paused') {
            await call('download-start', { url: record.source, id: record.id });
        } else if (method === 'resume' && ['error', 'canceled'].includes(record.status)) {
            const oldId = record.id;
            await start(record);
            transfers.delete(oldId);
            delete record.handoff;
            Object.assign(record, { status: 'running', received: 0, total: 0, error: null });
            await write(record);
            update('NativeRemove', oldId);
            publish(record, true);
            for (const asset of record.assets.filter(a => a.status === 'error')) {
                transfers.delete(asset.transfer);
                await start(record, asset);
                asset.status = 'pending';
                await write(record);
            }
        }
        return null;
    };
    return {
        open: () => schedule(async () => {
            try { await open(); }
            catch (error) { ready = false; update('NativeReady', false); throw error; }
        }),
        event: value => schedule(() => onEvent(value)),
        command: (method, arg) => schedule(() => command(method, arg)),
    };
};
