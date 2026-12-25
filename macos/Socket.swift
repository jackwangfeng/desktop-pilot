import Darwin
import Foundation

/// One ordered JSONL stream per viewer in a private, pre-existing directory.
/// The socket is local only. SSH may forward it from a trusted client.
final class LocalSocket {
  typealias Handler = @MainActor ([String: Any]) async -> [String: Any]
  struct Streams {
    let request: @MainActor (Int32, [String:Any]) async -> [String:Any]
    let closed: @MainActor (Int32) -> Void
  }
  private let worker: Worker

  init(path: String, streams: Streams? = nil, onDisconnect: (@MainActor () -> Void)? = nil, handler: @escaping Handler) throws {
    let worker = try Worker(path: path, streams: streams, onDisconnect: onDisconnect, handler: handler)
    self.worker = worker
    DispatchQueue(label: "DesktopPilot.socket", qos: .userInitiated).async {
      worker.run()
    }
  }

  func stop() { worker.stop() }
  deinit { stop() }

  private final class Worker: @unchecked Sendable {
    let path: String
    let handler: Handler
    let onDisconnect: (@MainActor () -> Void)?
    let listener: Int32
    let lock = NSLock()
    var stopped = false
    let streams: Streams?
    var clients = Set<Int32>()

    private static func failure(_ code: Int32 = errno) -> NSError {
      NSError(domain: NSPOSIXErrorDomain, code: Int(code))
    }

    init(path: String, streams: Streams? = nil, onDisconnect: (@MainActor () -> Void)?, handler: @escaping Handler) throws {
      self.streams = streams
      self.onDisconnect = onDisconnect
      let name = Array(path.utf8) + [UInt8(0)]
      var address = sockaddr_un()
      guard path.hasPrefix("/"), !path.utf8.contains(0),
        name.count <= MemoryLayout.size(ofValue: address.sun_path)
      else {
        throw Self.failure(ENAMETOOLONG)
      }
      let parent = (path as NSString).deletingLastPathComponent
      var info = stat()
      guard lstat(parent, &info) == 0, info.st_uid == geteuid(),
        info.st_mode & S_IFMT == S_IFDIR, info.st_mode & 0o077 == 0
      else {
        throw Self.failure(EACCES)
      }
      address.sun_family = sa_family_t(AF_UNIX)
      address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
      withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: name) }
      let fd = socket(AF_UNIX, SOCK_STREAM, 0)
      guard fd >= 0 else { throw Self.failure() }
      let bound = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
          Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
        }
      }
      guard bound == 0 else {
        let error = Self.failure()
        close(fd)
        throw error
      }
      guard chmod(path, 0o600) == 0, fcntl(fd, F_SETFD, FD_CLOEXEC) == 0,
        fcntl(fd, F_SETFL, O_NONBLOCK) == 0, listen(fd, 8) == 0
      else {
        let error = Self.failure()
        close(fd)
        unlink(path)
        throw error
      }
      self.path = path
      self.listener = fd
      self.handler = handler
    }

    func stop() {
      lock.lock()
      defer { lock.unlock() }
      guard !stopped else { return }
      stopped = true
      for client in clients { shutdown(client, SHUT_RDWR) }
      unlink(path)
    }

    var running: Bool {
      lock.lock()
      defer { lock.unlock() }
      return !stopped
    }

    func run() {
      defer {
        close(listener)
        stop()
      }
      var event = pollfd(fd: listener, events: Int16(POLLIN), revents: 0)
      while running {
        let ready = poll(&event, 1, 150)
        if ready == 0 || (ready < 0 && errno == EINTR) { continue }
        guard ready > 0 else { return }
        let fd = accept(listener, nil, nil)
        if fd < 0 {
          if errno == EINTR || errno == EAGAIN { continue }
          return
        }

        var enabled: Int32 = 1
        guard
          setsockopt(
            fd, SOL_SOCKET, SO_NOSIGPIPE, &enabled,
            socklen_t(MemoryLayout<Int32>.size)) == 0,
          fcntl(fd, F_SETFD, FD_CLOEXEC) == 0,
          fcntl(fd, F_SETFL, 0) == 0
        else { close(fd); continue }
        lock.lock()
        guard !stopped, clients.count < 6 else { lock.unlock(); close(fd); continue }
        clients.insert(fd)
        lock.unlock()
        if streams == nil { connected(fd) }
        else { DispatchQueue.global(qos: .userInitiated).async { self.connected(fd) } }
      }
    }

    private func connected(_ fd: Int32) {
      serve(fd)
      DispatchQueue.main.sync {
        if let streams { streams.closed(fd) } else { onDisconnect?() }
      }
      lock.lock()
      clients.remove(fd)
      close(fd)
      lock.unlock()
    }

    private func serve(_ fd: Int32) {
      var chunk = [UInt8](repeating: 0, count: 8192)
      var line = Data()
      while running {
        let count = recv(fd, &chunk, 8192, 0)
        if count < 0 && errno == EINTR { continue }
        guard count > 0 else { return }
        for byte in chunk.prefix(count) {
          if byte == 10 {
            guard running, reply(fd, line) else { return }
            line.removeAll(keepingCapacity: true)
          } else {
            guard line.count < 8192 + 6 * 1_048_576 else { return }
            line.append(byte)
          }
        }
      }
    }

    private final class Response: @unchecked Sendable {
      let ready = DispatchSemaphore(value: 0)
      var data = Data("{\"ok\":false,\"error\":\"bad_request\"}".utf8)
    }

    private func reply(_ fd: Int32, _ line: Data) -> Bool {
      let response = Response()
      if let request = try? JSONSerialization.jsonObject(with: line) as? [String: Any] {
        Task { @MainActor in
          guard self.running else {
            response.ready.signal()
            return
          }
          let value: [String:Any]
          if let streams = self.streams { value = await streams.request(fd, request) }
          else { value = await self.handler(request) }
          // Encode large responses outside the UI thread.
          DispatchQueue.global(qos: .userInitiated).async {
            if JSONSerialization.isValidJSONObject(value),
              let bytes = try? JSONSerialization.data(
                withJSONObject: value,
                options: .withoutEscapingSlashes)
            {
              response.data = bytes
            } else {
              response.data = Data("{\"ok\":false,\"error\":\"invalid_response\"}".utf8)
            }
            response.ready.signal()
          }
        }
        while response.ready.wait(timeout: .now() + 0.15) == .timedOut {
          if !running { return false }
        }
      }
      response.data.append(10)
      return response.data.withUnsafeBytes { bytes in
        var offset = 0
        while offset < bytes.count {
          let count = send(
            fd, bytes.baseAddress!.advanced(by: offset),
            bytes.count - offset, 0)
          if count < 0 && errno == EINTR { continue }
          guard count > 0 else { return false }
          offset += count
        }
        return true
      }
    }
  }
}
