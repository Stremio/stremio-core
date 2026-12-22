const Bridge = require('../bridge');

const bridge = new Bridge(self, self);

self.init = async ({ appVersion, shellVersion, platform, os, notificationTemplates }) => {
    // TODO remove the document shim when this PR is merged
    // https://github.com/cfware/babel-plugin-bundled-import-meta/pull/26
    self.document = {
        // Inline workers have a blob URL, which isn't a valid base
        baseURI: 'http://localhost'
    };
    self.app_version = appVersion;
    self.shell_version = shellVersion;
    self.client_info = JSON.stringify({ platform, os, notificationTemplates });
    self.get_location_hash = async () => bridge.call(['location', 'hash'], []);
    self.local_storage_get_item = async (key) => bridge.call(['localStorage', 'getItem'], [key]);
    self.local_storage_set_item = async (key, value) => bridge.call(['localStorage', 'setItem'], [key, value]);
    self.local_storage_remove_item = async (key) => bridge.call(['localStorage', 'removeItem'], [key]);
    const { default: initialize_api, initialize_runtime, get_state, get_debug_state, dispatch, analytics, decode_stream, encode_stream } = require('./stremio_core_web.js');
    self.getDebugState = get_debug_state;
    self.dispatch = dispatch;
    const downloads = require('./downloads')(
        (method, arg) => bridge.call(['shellDownloadCall'], [method, arg]), dispatch
    );
    self.getState = get_state;
    self.openNativeDownloads = downloads.open;
    self.nativeDownloadEvent = downloads.event;
    self.download_command = downloads.command;
    self.analytics = analytics;
    self.decodeStream = decode_stream;
    self.encodeStream = encode_stream;
    await initialize_api({ module_or_path: require('./stremio_core_web_bg.wasm') });
    await initialize_runtime((event) => bridge.call(['onCoreEvent'], [event]));
};
