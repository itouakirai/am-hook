#pragma once
#include "native_joc_signal_source.hpp"
#include "atmos_playback_decoder.hpp"
#include "decoder_render_configuration.hpp"
#include "../eac3/native_time_slice_decoder.hpp"
#include "../eac3/time_slice_source.hpp"
namespace MagicAapSpatial::AppleAtmos {
// SilenceUntilVerifiedObjects is an opt-in portable safety policy. Apple
// AudioToolbox clears direct PCM output before codec invocation, supporting
// silence for missing OAM there. Our transition resets/warmup remain separate
// policy choices, not verified Apple recovery behavior.
// PreserveRendererAcrossGaps follows the verified missing-OAM skip: output
// silence without advancing/resetting OAR. Verified returning companion
// packets render padded base PCM until object reconstruction resumes.
// Sequence comparisons cover the documented six-plane native stream scope.
enum class NativeRecoveryPolicy {Strict,SilenceUntilVerifiedObjects,PreserveRendererAcrossGaps};
// Accepts an existing demuxer's compressed-frame source. This does not depend
// on FFmpeg decoding or its boundary export. Caller chooses explicit BED gain
// controls and handles the native decoder's currently supported stream scope.
inline std::unique_ptr<PlaybackDecoder> CreateNativeAtmosPlayback(
    std::unique_ptr<CompressedFrameSource> frames,Eac3::DecoderGainControl controls,Eac3::TargetLevelGain targetGain={},
    NativeRecoveryPolicy recovery=NativeRecoveryPolicy::Strict) {
    frames=std::make_unique<Eac3TimeSliceSource>(std::move(frames));
    std::unique_ptr<SignalPcmSource> source;
    if(recovery==NativeRecoveryPolicy::Strict)source=std::make_unique<DecodedJocSignalSource<NativeTimeSlicePcmDecoder>>(std::move(frames),controls);
    else if(recovery==NativeRecoveryPolicy::SilenceUntilVerifiedObjects)
        source=std::make_unique<DecodedJocSignalSource<NativeTimeSlicePcmDecoder,true>>(std::move(frames),controls);
    else if(recovery==NativeRecoveryPolicy::PreserveRendererAcrossGaps)
        source=std::make_unique<DecodedJocSignalSource<NativeTimeSlicePcmDecoder,true,true>>(std::move(frames),controls);
    else throw std::invalid_argument("Unknown native Atmos recovery policy");
    return std::make_unique<AtmosSpeakerPlaybackDecoder>(std::move(source),DecoderRenderConfiguration(Atmos714),
        std::vector<unsigned>{1,2,3,4,5,6,33,34,13,15,52,54},PresentationPriming{0,JocDecoderDelay},false,targetGain);
}
}
