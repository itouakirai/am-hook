#pragma once
#include "decoder_gain.hpp"

namespace MagicAapSpatial::Eac3 {
struct SubstreamGainInput {
    DecoderGainMetadata metadata;
    // Low word is dynrnge; high word is the signed decoder dynamic-range
    // value. Keep both words when copying mainprogram's backup descriptor.
    std::array<std::uint32_t,6> controls{};
};
struct SharedSubstreamGain {
    bool dependentOwnsGain{};
    DecoderGainMetadata metadata;
    std::array<std::uint32_t,6> controls{};
};
// Valid paired streams: mainprogram_process 0x38C28C..0x38C568 and
// 0x38AEFC..0x38AFC0. Dialogue comes from the independent stream. If enabled,
// dependent compression takes ownership of both streams' DRC calculation.
// The caller must preserve each stream's own descriptor control word when
// exporting BED's gain: BED copies back only exponent and mantissa.
inline SharedSubstreamGain SelectSubstreamGain(const SubstreamGainInput& independent,
    const SubstreamGainInput& dependent,bool disableDependentCompression=false) noexcept {
    const bool fromDependent=!disableDependentCompression && dependent.metadata.compressionPresent!=0;
    const auto& selected=fromDependent?dependent:independent;
    auto metadata=selected.metadata;metadata.dialogue=independent.metadata.dialogue;
    return {fromDependent,metadata,selected.controls};
}
}
