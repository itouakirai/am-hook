#pragma once
#include "decoder_gain.hpp"

namespace MagicAapSpatial::Eac3 {
enum class CompressionMode : std::uint16_t {
    Custom0,Custom1,Line,Rf,PortableL8,PortableL11,PortableL14,PortableTest
};
// ACDDPAtmosDecoder's constructor clears cut/boost. Initialize supplies a
// scale of 100 and passes these words through UDC to BED without a new default.
// Dialogue normalization is caller policy, not an inferred song property.
struct DecoderGainPolicy {
    DecoderGainControl control{0,0,100,0,0};
    void SetDialogueNormalization(bool enabled,bool rfPreference=false) {
        // SetDialogueNormalizationStatus 0x57C64. This setter preserves
        // suppression and prior cut/boost except when enabling RF preference.
        if(enabled)control.mode=std::uint16_t(CompressionMode::Line);
        else if(rfPreference) {
            control.mode=std::uint16_t(CompressionMode::Rf);
            control.cutPercent=100;control.boostPercent=100;
        } else control.mode=std::uint16_t(CompressionMode::Custom0);
    }
};
}
