import Flutter
import UIKit

// the method and event channels in front of AlkoveBridge, as React Native's module is
public final class AlkoveFlutterPlugin: NSObject, FlutterPlugin, FlutterStreamHandler {
  private var sink: FlutterEventSink?
  private lazy var bridge = AlkoveBridge { [weak self] id, type, json in
    DispatchQueue.main.async { self?.sink?(["id": Int(id), "type": type, "json": json]) }
  }

  public static func register(with registrar: FlutterPluginRegistrar) {
    let instance = AlkoveFlutterPlugin()
    registrar.addMethodCallDelegate(instance, channel: FlutterMethodChannel(name: "ai.alkove/alkove", binaryMessenger: registrar.messenger()))
    FlutterEventChannel(name: "ai.alkove/events", binaryMessenger: registrar.messenger()).setStreamHandler(instance)
  }

  public func onListen(withArguments arguments: Any?, eventSink events: @escaping FlutterEventSink) -> FlutterError? {
    sink = events
    return nil
  }

  public func onCancel(withArguments arguments: Any?) -> FlutterError? {
    sink = nil
    return nil
  }

  public func detachFromEngine(for registrar: FlutterPluginRegistrar) {
    bridge.closeAll()
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    let a = call.arguments as? [String: Any] ?? [:]
    let id = (a["id"] as? NSNumber)?.doubleValue ?? 0
    let str = { (k: String) in a[k] as? String ?? "" }
    let strs = { (k: String) in a[k] as? [String] ?? [] }
    let flag = { (k: String) in a[k] as? Bool ?? false }
    let done: AlkoveBridge.Done = { json, code, message in
      DispatchQueue.main.async { result(code == nil ? Self.decoded(json) : FlutterError(code: code!, message: message, details: nil)) }
    }
    switch call.method {
    case "configure":
      bridge.configure(str("config"))
      result(nil)
    // the system asks for the microphone when an input opens it
    case "mic": result(true)
    case "compile": bridge.compile(str("text"), langs: strs("langs"), done: done)
    case "commands": bridge.commands(str("spec"), langs: strs("langs"), done: done)
    case "preload": bridge.preload(id, usage: str("usage"), voiceprint: flag("voiceprint"), typedWords: flag("typedWords"), langs: strs("langs"), wake: str("wake")) { _, code, message in
        DispatchQueue.main.async { result(code == nil ? nil : FlutterError(code: code!, message: message, details: nil)) }
      }
    case "cached": result(bridge.cached(str("usage"), voiceprint: flag("voiceprint"), typedWords: flag("typedWords"), langs: strs("langs"), wake: str("wake")))
    case "start": bridge.start(id, kind: str("kind"), options: str("options"), done: done)
    case "call":
      bridge.call(id, method: str("method"), arg: str("arg"))
      result(nil)
    case "recent": bridge.recent(id, done: done)
    case "record": bridge.record(id, seconds: (a["seconds"] as? NSNumber)?.doubleValue ?? 0, done: done)
    case "stats": bridge.stats(id, done: done)
    case "close":
      bridge.close(id)
      result(nil)
    default: result(FlutterMethodNotImplemented)
    }
  }

  // the bridge's answers are JSON or base64 strings: the Dart side reads them as React Native's does
  private static func decoded(_ json: String?) -> Any? { json }
}
