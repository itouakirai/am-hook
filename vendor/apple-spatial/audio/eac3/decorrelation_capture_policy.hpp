#pragma once

namespace MagicAapSpatial::Eac3 {
inline bool DecorrelationChannelEligible(unsigned codingMode,unsigned channelId)noexcept {
    return !(((codingMode==3 || codingMode==7) && channelId==1) ||
             (codingMode==4 && channelId==3));
}
struct DecorrelationCapturePolicy {bool mix=false,capture=false;};
// BED 0x379600..0x3796A4. Short-block channels still mix the delayed
// all-pass output but do not put the current short spectrum into its history.
inline DecorrelationCapturePolicy SelectDecorrelationCapture(unsigned codingMode,unsigned channelId,
    bool coupling,bool participating,bool shortBlock,float level)noexcept {
    const bool mix=coupling && participating && DecorrelationChannelEligible(codingMode,channelId) && level>=-0.65625f;
    return {mix,mix && !shortBlock};
}
}
