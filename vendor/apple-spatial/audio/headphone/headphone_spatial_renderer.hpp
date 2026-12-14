#pragma once
#include "../dsp/partitioned_convolver.hpp"
#include "../dsp/biquad.hpp"
#include "../../src/runtime_config.hpp"
#include "../scotty/scotty_upmixer.hpp"
#include "../spatial_preset.hpp"
#include "apple_room_decorrelation.hpp"
#include "apple_binaural_ir.hpp"
#include "apple_directional_delay.hpp"
#include "../listener_rotation.hpp"
#include <memory>

namespace MagicAapSpatial {
struct HeadphoneDiagnosticBypass {
    bool early=false,late=false,roomDecorrelation=false,surroundDecorrelation=false,surroundShelf=false;
    bool upmixer=false,lfe=false,direct=false;
};
// Portable headphone-renderer composition for fixed, tracked, and channel input.
// Descriptive local name, not a recovered Apple class name. See DSP_ARCHITECTURE.md.
// Experimental reconstruction. See FIXED_MODE.md for verified vs provisional stages.
class HeadphoneSpatialRenderer {
public:
    HeadphoneSpatialRenderer(const std::filesystem::path& assets, SpatialPreset preset,HeadphoneDiagnosticBypass bypass={},bool moving=false, std::span<const unsigned> channelLabels={});
    // Worker-only, serialized with Process. Allocates/interpolates IRs. Pose is
    // already in renderer coordinates; no raw headset-frame conversion here.
    void SetListenerRotation(ListenerRotation rotation);
    struct PreparedRotation {
        std::vector<std::vector<Dsp::Complex>> direct,early;
        std::vector<float> delays;
    };
    // Prepare on a worker; reads only immutable configuration. Apply on the
    // processing thread; copies prepared spectra without allocation or FFTs.
    PreparedRotation PrepareRotation(ListenerRotation rotation)const;
    void ApplyRotation(const PreparedRotation& rotation);
    // Consumes the spectra and returns retired buffers in rotation. Destroy or
    // reuse rotation on the preparation worker, never on the audio callback.
    void ExchangeRotation(PreparedRotation& rotation);
    void Process(const float* left,const float* right,float* outLeft,float* outRight,std::size_t frames);
    // Decoded channel PCM: uses the multichannel preset and bypasses ScottyUpmixer.
    void ProcessChannels(std::span<const float* const> channels,float* outLeft,float* outRight,std::size_t frames);
    // Audio-thread-only diagnostic mix; no graph rebuild or filter reset.
    void SetLayers(unsigned mask){if(movingHrir_)layerMask_=mask&7;}
    void BeginMetering(bool enabled){metering_=enabled;channelPeaks_.fill(0);}
    const std::array<float,6>& ChannelPeaks()const{return channelPeaks_;}
    const auto& ChannelDirections()const{return baseDirections_;}
    void Reset();
    static constexpr std::size_t LatencyFrames() {return ScottyUpmixer::latency+Dsp::PartitionedConvolver::block;}
    // Includes finite IRs and a conservative decay allowance for recursive filters.
    std::size_t DrainFrames() const {return (channelInput_?Dsp::PartitionedConvolver::block:LatencyFrames())+tail_+int(Runtime::SampleRate);}
private:
    void ProcessInput(const float* left,const float* right,std::span<const float* const> planes,float* outLeft,float* outRight,std::size_t frames);
    static constexpr std::size_t MaxChannels=16;
    unsigned layerMask_=7;
    std::array<float,3> layerGains_{1,1,1};
    bool metering_=false;std::array<float,6> channelPeaks_{};
    static constexpr float LayerRampStep=1.f/960.f; // 20 ms at the renderer's 48 kHz.
    bool channelInput_=false;
    std::vector<unsigned> labels_;
    std::unique_ptr<ScottyUpmixer> upmixer_;
    std::vector<Dsp::Biquad> lfeLowpass_;
    std::vector<Dsp::PartitionedConvolver> filters_;
    std::vector<Dsp::PartitionedConvolver> lateFilters_;
    std::vector<Dsp::PartitionedConvolver> earlyFilters_;
    std::vector<AppleDirectionalDelay> directDelays_;
    std::unique_ptr<AppleBinauralIrDataset> movingHrir_,movingBrir_;
    std::vector<std::array<float,2>> baseDirections_{},lastDirections_{};
    std::vector<float> directGain_{},earlyGain_{};
    std::vector<std::size_t> directSpectrumSizes_,earlySpectrumSizes_;
    std::size_t directPadding_=0,roomPadding_=0;
    std::vector<float> earlyWindow_;
    bool refreshDirections_=false;
    std::vector<float> lateSend_{};
    std::vector<AppleRoomDecorrelation> lateDecorrelation_;
    std::size_t tail_=0;
    HeadphoneDiagnosticBypass bypass_;
    std::array<std::array<float,ScottyUpmixer::latency>,2> bypassDelay_{};
    std::size_t bypassPosition_=0;
};
}
