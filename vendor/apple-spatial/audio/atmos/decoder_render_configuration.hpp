#pragma once
#include "apple_atmos_layout.hpp"
#include "../oar/speaker_pcm_renderer.hpp"

namespace MagicAapSpatial::AppleAtmos {
// ACDDPAtmosDecoder::Initialize 0x57EB8, constants 0x918580/0x918590.
// These are the selected native decoder route's limits, not generic OAR defaults.
namespace DecoderRoute {
inline constexpr unsigned FrameSamples=1536, MaximumSignals=32;
inline constexpr unsigned SampleRate=48000, RenderBlockSamples=32;
// init_speaker_config_independent 0x5EF558 supplies these to oamd_framer_init.
inline constexpr unsigned MetadataCapacity=8, MaximumMetadataAge=10240;
inline constexpr int BassCutoffIndex=-1;
}

// Portable route builder. Apple selects a supported layout from the requested
// output format; our player explicitly requests Atmos714 before headphone DSP.
// AudioQueueObject::GetProposedIOFormat (0x195D416A8) also forces 7.1.4
// when no recognized client/stream Atmos layout exists and the stream has
// <=12 channels, behind CoreAudioServices/Atmos_9_1_6_Decoder. This supports
// the fallback choice, but does not prove QuickTime takes it on every route.
inline AppleOar::PcmRenderConfiguration DecoderRenderConfiguration(DecoderLayout layout) {
    AppleOar::PcmRenderConfiguration config;
    config.speakers=ExpandSpeakerConfiguration(layout.configuration);
    const auto trim=TrimForSpeakers(config.speakers);
    config.trimLayout=int(trim.layout);config.automaticTrimDb=trim.automaticDb;
    config.maximumSignals=DecoderRoute::MaximumSignals;
    config.metadataCapacity=DecoderRoute::MetadataCapacity;
    config.maximumMetadataAge=DecoderRoute::MaximumMetadataAge;
    config.outputLimiter=true;
    config.bass.sampleRate=DecoderRoute::SampleRate;
    config.bass.blockSamples=DecoderRoute::RenderBlockSamples;
    config.bass.cutoffIndex=DecoderRoute::BassCutoffIndex;
    // Portable destination index. Cutoff -1 disables extraction regardless of
    // this index; native init instead stores -1 as its inactive destination.
    config.bass.lfeOutput=(config.speakers&8)?std::popcount(config.speakers&7):-1;
    return config;
}
}
