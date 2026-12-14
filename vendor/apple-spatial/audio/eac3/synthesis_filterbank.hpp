#pragma once
#include "dct_iv.hpp"
#include "synthesis_output.hpp"

namespace MagicAapSpatial::Eac3 {
// bed_decfrm spectral-to-PCM section. Frame parsing still supplies the short
// block and clipping decisions. Each channel keeps its own overlap history.
class SynthesisFilterbank {
    DctIV<128> shortDct_;
    DctIV<256> longDct_;
public:
    void Transform(std::span<const float,256> coefficients,bool shortBlocks,
        bool clipTransform,std::span<float,256> transformed) const {
        std::array<float,256> input{},output{};
        PrepareDctInput(coefficients,input,shortBlocks);
        if(shortBlocks) {
            shortDct_.Execute(std::span(input).first<128>(),std::span(output).first<128>());
            shortDct_.Execute(std::span(input).last<128>(),std::span(output).last<128>());
        } else longDct_.Execute(input,output);
        RestoreDctOutput(output,transformed,shortBlocks,clipTransform);
    }
    void Process(std::span<const float,256> coefficients,bool shortBlocks,
        bool clipTransform,std::span<float,128> history,std::span<float,256> pcm) const {
        std::array<float,256> transformed;
        Transform(coefficients,shortBlocks,clipTransform,transformed);
        WindowOverlap(transformed,history,pcm);
    }
};
}
