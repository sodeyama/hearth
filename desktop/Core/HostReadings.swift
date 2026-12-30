import CoreGraphics
import Foundation
import IOKit.ps
import Metal

struct CPUCounter {
    let ticks: [UInt32]
    let time: ContinuousClock.Instant

    static func read() -> Self? {
        let host = mach_host_self()
        defer { mach_port_deallocate(mach_task_self_, host) }
        var values = [integer_t](repeating: 0, count: Int(CPU_STATE_MAX))
        var count = mach_msg_type_number_t(values.count)
        guard host_statistics(host, HOST_CPU_LOAD_INFO, &values, &count) == KERN_SUCCESS,
              Int(count) == values.count else { return nil }
        return Self(ticks: values.map { UInt32(bitPattern: $0) }, time: .now)
    }

    func percent(since old: Self) -> Int? {
        let interval = old.time.duration(to: time)
        guard interval >= .milliseconds(500), interval <= .seconds(10),
              old.ticks.count == ticks.count, ticks.count == Int(CPU_STATE_MAX) else { return nil }
        var total = 0
        var idle = 0
        for i in ticks.indices {
            guard ticks[i] >= old.ticks[i] else { return nil }
            let difference = Int(ticks[i] - old.ticks[i])
            if i == Int(CPU_STATE_IDLE) { idle = difference }
            total += difference
        }
        return total == 0 ? nil : (100 * (total - idle) + total / 2) / total
    }
}

struct HostReadings {
    let memory = ProcessInfo.processInfo.physicalMemory
    let recommended = MTLCreateSystemDefaultDevice()?.recommendedMaxWorkingSetSize

    private func power() -> Bool? {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let source = IOPSGetProvidingPowerSourceType(info)?.takeUnretainedValue() else { return nil }
        if source as String == kIOPMACPowerKey { return true }
        if source as String == kIOPMBatteryPowerKey || source as String == kIOPMUPSPowerKey { return false }
        return nil
    }

    private func idle() -> Int? {
        guard let any = CGEventType(rawValue: .max) else { return nil }
        let value = CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: any)
        return value.isFinite && (0..<31_536_000).contains(value) ? Int(value) : nil
    }

    func sample(cpu: Int?, pressure: Pressure?) -> Sample {
        let heat: Heat? = switch ProcessInfo.processInfo.thermalState {
        case .nominal: .nominal
        case .fair: .fair
        case .serious: .serious
        case .critical: .critical
        @unknown default: nil
        }
        return Sample(date: .now, power: power(), heat: heat, idleSeconds: idle(), cpu: cpu, pressure: pressure)
    }
}
