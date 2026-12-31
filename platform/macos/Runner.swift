import Foundation
import Darwin

struct LabError: LocalizedError {
    var message: String
    init(_ text: String) { message = text }
    var errorDescription: String? { message }
}

// Only the bundled CLI receives keystrokes. No shell, network listener or terminal window.
final class Runner {
    static let executable = Bundle.main.executableURL!.deletingLastPathComponent()
        .appendingPathComponent("device-lab")
    private let task = Process()
    private var input: FileHandle?
    let group = DispatchGroup()

    func start(_ args: [String], password: String? = nil, video: (([String]) -> () -> Void)? = nil, line: @escaping (Bool, [String]) -> Void,
               end: @escaping (Int32) -> Void) throws {
        let terminal: FileHandle
        if let password {
            // A private pipe keeps the one-time password out of argv, terminal echo and logs.
            let pipe = Pipe()
            terminal = pipe.fileHandleForReading
            input = pipe.fileHandleForWriting
            try input?.write(contentsOf: Data((password + "\n").utf8))
        } else {
            var master: Int32 = -1, slave: Int32 = -1
            guard openpty(&master, &slave, nil, nil, nil) == 0 else { throw LabError("无法创建确认终端") }
            input = FileHandle(fileDescriptor: master, closeOnDealloc: true)
            terminal = FileHandle(fileDescriptor: slave, closeOnDealloc: true)
        }
        defer { try? terminal.close() }
        task.executableURL = Self.executable
        task.arguments = args
        task.standardInput = terminal
        let out = Pipe(), err = Pipe()
        task.standardOutput = out
        task.standardError = err
        try task.run()
        for (isError, pipe) in [(true, err), (false, out)] {
            DispatchQueue.global(qos: .userInitiated).async(group: group) {
                // Bounded delivery keeps a burst of log lines off the main queue.
                let slots = DispatchSemaphore(value: 3)
                var buffer = Data()
                while true {
                    let bytes = pipe.fileHandleForReading.availableData
                    if bytes.isEmpty { break }
                    buffer.append(bytes)
                    guard let i = buffer.lastIndex(of: 10) else { continue }
                    let lines = buffer[..<i].split(separator: 10, omittingEmptySubsequences: false)
                        .suffix(500).map { String(decoding: $0, as: UTF8.self) }
                    buffer.removeSubrange(...i)
                    slots.wait()
                    let render = isError ? nil : video?(lines)
                    DispatchQueue.main.async {
                        defer { slots.signal() }
                        if let render {render()} else {line(isError, lines)}
                    }
                }
            }
        }
        DispatchQueue.global().async(group: group) { [task] in task.waitUntilExit() }
        group.notify(queue: .main) { [self] in
            try? input?.close()
            end(task.terminationStatus)
        }
    }

    private let writer = DispatchQueue(label: "OmniHand.desktop.pipe")
    func sendDesktop(_ line: String) {
        guard let input, task.isRunning else { return }
        writer.async {
            try? input.write(contentsOf: Data((line+"\n").utf8))
        }
    }

    func confirm() throws {
        guard task.isRunning, let input else { throw LabError("连接已结束") }
        try input.write(contentsOf: Data("yes\n".utf8))
    }

    func stop(graceful: Bool, endSession: Bool = false) {
        guard task.isRunning else { return }
        if graceful {
            try? input?.write(contentsOf: Data((endSession ? "end\n" : "\n").utf8))
            DispatchQueue.global().asyncAfter(deadline: .now()+3) { [task] in
                if task.isRunning { task.terminate() }
            }
        } else { task.terminate() }
    }

    // One-shot JSON commands only. Run off the main thread.
    static func query(_ args: [String], input: Data? = nil) throws -> Data {
        let process = Process(), pipe = Pipe()
        process.executableURL = executable
        process.arguments = args
        let source = Pipe()
        if let input {
            guard input.count < 4096 else { throw LabError("输入过长") }
            try source.fileHandleForWriting.write(contentsOf: input)
            try source.fileHandleForWriting.close()
            process.standardInput = source
        } else { process.standardInput = FileHandle.nullDevice }
        process.standardOutput = pipe
        let diagnostics = Pipe()
        process.standardError = diagnostics
        try process.run()
        // Status messages may precede a JSON reply. Drain both pipes concurrently.
        final class ErrorOutput { var data = Data() }
        let output = ErrorOutput(), done = DispatchGroup()
        DispatchQueue.global().async(group:done) {
            output.data = diagnostics.fileHandleForReading.readDataToEndOfFile()
        }
        let bytes = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        done.wait()
        guard process.terminationStatus == 0 else {
            throw LabError(String(decoding: output.data.suffix(500), as: UTF8.self)
                .replacingOccurrences(of: "Error: ", with: "").trimmingCharacters(in: .whitespacesAndNewlines))
        }
        return bytes
    }
}
