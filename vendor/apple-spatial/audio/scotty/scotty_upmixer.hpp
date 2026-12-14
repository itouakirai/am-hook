#pragma once
#include "scotty_stft_upmixer.hpp"
namespace MagicAapSpatial {
// Portable AU-facing stereo/5.1 adapter. Apple output mapping: AudioDSP 0x4AD23C.
// This implements only the supplied stereo presets, not every AUScotty layout.
class ScottyUpmixer {
public:
    static constexpr std::size_t fftSize=ScottySTFTUpmixer::fftSize,hop=ScottySTFTUpmixer::hop;
    static constexpr std::size_t bins=ScottySTFTUpmixer::bins,channels=6,latency=ScottySTFTUpmixer::latency;
    ScottyUpmixer(ScottyParameters parameters,const std::filesystem::path& tables):stft_(parameters,tables){}
    std::array<float,channels> Process(float left,float right){
        auto internal=stft_.Process(left,right);std::array<float,channels> result{};
        for(int c=0;c<4;++c)result[c]=internal[c];
        for(int c=0;c<4;++c)result[4+c%2]+=internal[4+c];
        return result;
    }
    void Reset(){stft_.Reset();}
    void DiagnosticBypass(bool decorrelation,bool shelf){stft_.DiagnosticBypass(decorrelation,shelf);}
private:
    ScottySTFTUpmixer stft_;
};
}
