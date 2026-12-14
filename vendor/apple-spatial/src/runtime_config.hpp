#pragma once
#include <cstddef>
#include <cstdint>
#include <limits>
#include <stdexcept>
// Build switches use macros; typed constants keep units and scope explicit.
#ifndef MAGIC_AAP_TRACKING_LOG
#define MAGIC_AAP_TRACKING_LOG 0
#endif
namespace MagicAapSpatial::Runtime {
// Reconstructed coefficient tables currently require 48 kHz; this is not a tunable rate.
inline constexpr unsigned SampleRate=48000;
inline constexpr std::size_t TrackedReservePeriods=4;
inline constexpr std::size_t RenderBlockFrames=2048;
inline constexpr std::size_t TrackedBlockFrames=256;
inline constexpr std::size_t QueueCapacityFrames=16384;
inline constexpr std::size_t TrackedReserveFrames=3072;
inline constexpr std::uint64_t PosePeriodUs=5000;
inline constexpr std::uint64_t SourcePeriodUs=20000;
inline constexpr std::uint64_t StreamTimeoutUs=480000;
inline constexpr std::uint64_t FusionTimeoutUs=500000;
inline constexpr std::uint32_t UnknownJitterMs=0xffff;
inline constexpr std::size_t ReceiveBytes=4096;
inline constexpr std::size_t ReceiveQueueChunks=256;
inline constexpr unsigned ReadTimeoutMs=100;
inline constexpr unsigned ProbeTimeoutMs=1800;
// UI diagnostics only; these do not change Apple's pose timeout policy.
inline constexpr std::uint64_t MotionStartupNoticeUs=3000000;
inline constexpr std::uint64_t MotionStallNoticeUs=1000000;
inline constexpr unsigned DiagnosticRows=3600;
inline constexpr unsigned TimingDiagnosticRows=20000;

inline std::uint64_t AdvancePeriodicDeadline(std::uint64_t deadline,
    std::uint64_t now,std::uint64_t period) {
    if(!period)throw std::invalid_argument("Periodic deadline requires a nonzero period");
    if(deadline>now)return deadline;
    const auto elapsedPeriods=(now-deadline)/period;
    if(elapsedPeriods==std::numeric_limits<std::uint64_t>::max())
        return std::numeric_limits<std::uint64_t>::max();
    const auto intervals=elapsedPeriods+1;
    if(intervals>(std::numeric_limits<std::uint64_t>::max()-deadline)/period)
        return std::numeric_limits<std::uint64_t>::max();
    return deadline+intervals*period;
}
inline constexpr std::uint64_t DiagnosticPeriodUs=1000000;
}
