import Foundation

/// What the front end is told about the page it inspects (`InspectorFrontendHost.debuggableInfo`),
/// which decides the tabs and features it shows.
public struct WebInspectorTarget: Sendable, Hashable, Codable {
    /// "web-page": a Safari tab or an app's `WKWebView`, reached through the `Target` domain.
    public var debuggableType: String
    /// "iOS" for an iPhone or iPad simulator.
    public var targetPlatformName: String
    /// The OS version, such as "27.0".
    public var targetProductVersion: String?
    /// The OS build, such as "24A5300a".
    public var targetBuildVersion: String?
    public var targetIsSimulator: Bool

    public init(
        debuggableType: String = "web-page", targetPlatformName: String = "iOS", targetProductVersion: String?,
        targetBuildVersion: String?, targetIsSimulator: Bool = true
    ) {
        self.debuggableType = debuggableType
        self.targetPlatformName = targetPlatformName
        self.targetProductVersion = targetProductVersion
        self.targetBuildVersion = targetBuildVersion
        self.targetIsSimulator = targetIsSimulator
    }

    /// A page on an iOS simulator.
    public static func iOSSimulator(version: String?, build: String?) -> WebInspectorTarget {
        WebInspectorTarget(targetProductVersion: version, targetBuildVersion: build)
    }

    /// The fields as the front end reads them; unknown versions are left out ("Unknown" there).
    var frontEndValue: [String: Any] {
        var value: [String: Any] = [
            "debuggableType": debuggableType, "targetPlatformName": targetPlatformName,
            "targetIsSimulator": targetIsSimulator,
        ]
        if let targetProductVersion { value["targetProductVersion"] = targetProductVersion }
        if let targetBuildVersion { value["targetBuildVersion"] = targetBuildVersion }
        return value
    }
}

/// The JavaScript `InspectorFrontendHost` the front end expects from its host, injected before
/// `Main.js` runs. Messages for the page and every host request go to Swift through one script
/// message handler, as `{kind, …}` objects; the page's messages come back through
/// `InspectorFrontendAPI.dispatchMessageAsync`. Nothing here reads or changes the messages.
///
/// What the host cannot do answers so the front end hides it: no docking, no loading files from
/// disk, no picking colors from the screen, no extensions, no certificates.
enum FrontEndHostScript {
    static let handlerName = "tetherInspectorHost"

    struct Settings {
        var target: WebInspectorTarget
        var localizedStringsURL: String?
        var backendCommandsURL: String?
        var zoomFactor: Double
        /// "ltr" or "rtl".
        var layoutDirection: String
    }

    static func source(_ settings: Settings) -> String {
        var config: [String: Any] = [
            "debuggableInfo": settings.target.frontEndValue,
            "zoomFactor": settings.zoomFactor,
            "layoutDirection": settings.layoutDirection,
        ]
        if let url = settings.localizedStringsURL { config["localizedStringsURL"] = url }
        if let url = settings.backendCommandsURL { config["backendCommandsURL"] = url }
        let json =
            (try? JSONSerialization.data(withJSONObject: config, options: [.sortedKeys]))
            .map { String(decoding: $0, as: UTF8.self) } ?? "{}"
        return template.replacingOccurrences(of: "__TETHER_CONFIG__", with: json)
            .replacingOccurrences(of: "__TETHER_HANDLER__", with: handlerName)
    }

    private static let template = #"""
        (function() {
        "use strict";
        const config = __TETHER_CONFIG__;
        const handler = window.webkit.messageHandlers.__TETHER_HANDLER__;
        const post = (kind, body) => handler.postMessage(Object.assign({kind: kind}, body || {}));
        let zoomFactor = config.zoomFactor;
        const nothing = function() {};

        window.InspectorFrontendHost = {
            // What the front end inspects, and how.
            platform: "mac",
            platformVersionName: "tahoe",
            isRemote: true,
            inspectionLevel: 1,
            debuggableInfo: config.debuggableInfo,
            localizedStringsURL: config.localizedStringsURL,
            backendCommandsURL: config.backendCommandsURL,
            supportsShowCertificate: false,
            supportsWebExtensions: false,
            supportsDiagnosticLogging: false,

            // The page.
            connect: nothing,
            loaded() { post("loaded"); },
            sendMessageToBackend(message) { post("send", {message: String(message)}); },

            // The window.
            bringToFront() { post("bringToFront"); },
            closeWindow() { post("closeWindow"); },
            reopen() { post("reopen"); },
            reset() { post("reopen"); },
            inspectedURLChanged(title) { post("title", {title: String(title)}); },
            inspectedPageDidNavigate: nothing,
            zoomFactor() { return zoomFactor; },
            setZoomFactor(factor) { zoomFactor = Number(factor) || 1; post("zoom", {factor: zoomFactor}); },
            setForcedAppearance(appearance) { post("appearance", {appearance: String(appearance)}); },
            userInterfaceLayoutDirection() { return config.layoutDirection; },
            supportsDockSide() { return false; },
            requestSetDockSide: nothing,
            setAttachedWindowHeight: nothing,
            setAttachedWindowWidth: nothing,
            setSheetRect: nothing,
            startWindowDrag: nothing,
            moveWindowBy: nothing,

            // What the person asks for.
            showContextMenu(event, items) {
                post("contextMenu", {x: event.clientX, y: event.clientY, items: items});
            },
            copyText(text) { post("copy", {text: String(text)}); },
            killText: nothing,
            openURLExternally(url) { post("openURL", {url: String(url)}); },
            canSave(mode) { return mode === "single-file"; },
            save(saveDatas, forceSaveAs) { post("save", {files: saveDatas, forceSaveAs: !!forceSaveAs}); },
            canLoad() { return false; },
            load(path) { return Promise.reject(new Error("not supported")); },
            getPath(object) { return (object instanceof File) ? "" : new Path2D(); },
            getCurrentX() { return 0; },
            getCurrentY() { return 0; },
            setPath: nothing,
            revealFileExternally: nothing,
            canPickColorFromScreen() { return false; },
            pickColorFromScreen() { return Promise.resolve(null); },
            showCertificate() { return false; },
            beep() { post("beep"); },

            // Not offered.
            isUnderTest() { return false; },
            isBeingInspected() { return false; },
            engineeringSettingsAllowed() { return false; },
            setAllowsInspectingInspector: nothing,
            unbufferedLog: nothing,
            logDiagnosticEvent: nothing,
            didShowExtensionTab: nothing,
            didHideExtensionTab: nothing,
            didNavigateExtensionTab: nothing,
            evaluateScriptInExtensionTab() { return Promise.reject(new Error("not supported")); },
        };

        // The element picker from Tether's mirror. In inspect mode the simulator's page neither
        // picks the element a touch lands on nor gets the touch, so the mirror takes the clicks
        // and asks here for the element at a point of the page (CSS pixels in the viewport): it is
        // highlighted on the device while the pointer is over it, and a click selects it in
        // Elements and ends inspect mode, as a pick on the device does.
        const pickGroup = "tether-pick";
        // The element at a point and, with `measure`, its border box (getBoundingClientRect, CSS
        // pixels in the layout viewport) as [x, y, width, height], read in the same round trip so
        // the mirror can draw the highlight the simulator's screen does not show.
        async function nodeAt(x, y, measure) {
            const target = WI.assumingMainTarget();
            if (!target || !target.RuntimeAgent) return null;
            const found = await target.RuntimeAgent.evaluate.invoke({
                expression: "document.elementFromPoint(" + Number(x) + ", " + Number(y) + ")",
                objectGroup: pickGroup, doNotPauseOnExceptionsAndMuteConsole: true,
            });
            if (!found || found.wasThrown || !found.result || found.result.subtype !== "node") return null;
            let rect = null;
            if (measure) {
                const measured = await target.RuntimeAgent.callFunctionOn.invoke({
                    objectId: found.result.objectId, returnByValue: true, doNotPauseOnExceptionsAndMuteConsole: true,
                    functionDeclaration: "function() { const r = this.getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; }",
                }).catch(() => null);
                if (measured && !measured.wasThrown && measured.result && Array.isArray(measured.result.value)) {
                    rect = measured.result.value;
                }
            }
            const object = WI.RemoteObject.fromPayload(found.result, target);
            const nodeId = await new Promise((resolve) => object.pushNodeToFrontend(resolve));
            target.RuntimeAgent.releaseObjectGroup.invoke({objectGroup: pickGroup}).catch(nothing);
            const node = nodeId ? WI.domManager.nodeForId(nodeId) : null;
            return node ? {node, rect} : null;
        }
        window.__tetherPicker = {
            async pickAt(x, y) {
                try {
                    const found = await nodeAt(x, y, false);
                    if (!found) return "none";
                    const node = found.node;
                    // Inspect mode ends on the page too (inspectElement only notes it here).
                    if (WI.domManager.inspectModeEnabled) WI.domManager.inspectModeEnabled = false;
                    WI.domManager.inspectElement(node.id);
                    return "picked";
                } catch (error) {
                    return "error: " + String(error && error.message || error);
                }
            },
            // {result: "highlighted", rect: [x, y, width, height]}, {result: "none"} or
            // {result: "error: …"}.
            async highlightAt(x, y) {
                try {
                    const found = await nodeAt(x, y, true);
                    if (!found) { WI.domManager.hideDOMNodeHighlight(); return {result: "none"}; }
                    found.node.highlight();
                    return {result: "highlighted", rect: found.rect};
                } catch (error) {
                    return {result: "error: " + String(error && error.message || error)};
                }
            },
        };
        })();
        """#
}
