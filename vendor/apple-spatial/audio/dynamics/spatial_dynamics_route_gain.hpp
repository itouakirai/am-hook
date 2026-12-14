#pragma once
#include "../../src/runtime_config.hpp"
#include "../assets_io/apple_asset.hpp"
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <optional>
#include <span>
#include <vector>
namespace MagicAapSpatial {
// AudioToolbox MEMixerChannel::VolumeChanged, ARM64 shared cache 0x195CC5D6C.
// This is the gain around the compressor, not the output/device volume.
struct SpatialDynamicsRouteGain {
    // Spatial-stereo.dspg initializes its host-driven volume parameter to -20 dB.
    // A live route may replace it through AudioToolbox's volume callback.
    static constexpr float GraphInitialVolumeDb=-20.f;
    // The Windows player has no live macOS route-volume value to supply.
    static constexpr float PlayerFallbackVolumeDb=0.f;
    float preDb,postDb;
    static SpatialDynamicsRouteGain FromSystemVolume(float systemDb,bool lateNight=false) {
        if(!std::isfinite(systemDb))throw std::invalid_argument("Nonfinite system volume");
        const float pre=lateNight?0.f:std::max(systemDb,-20.f);
        return {pre,-pre};
    }
    float PreLinear() const {return std::pow(10.f,preDb/20.f);}
    float PostLinear() const {return std::pow(10.f,postDb/20.f);}
};

}
