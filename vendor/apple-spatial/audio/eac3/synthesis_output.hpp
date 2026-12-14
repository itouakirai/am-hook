#pragma once
#include "transform_layout.hpp"
#include "window_overlap.hpp"
#include <array>

namespace MagicAapSpatial::Eac3 {
// Complete only the post-DCT section. The caller supplies either one 256-point
// DCT result or two consecutive 128-point results and owns channel history.
inline void SynthesizeDctOutput(std::span<const float,256> dctOutput,
    bool shortBlocks,bool clipTransform,std::span<float,128> history,
    std::span<float,256> pcm) {
    std::array<float,256> transformed{};
    RestoreDctOutput(dctOutput,transformed,shortBlocks,clipTransform);
    WindowOverlap(transformed,history,pcm);
}
}
