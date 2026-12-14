#pragma once
#include "../dsp/radix2_fft.hpp"
#include "../dsp/allpass_comb.hpp"
#include "scotty_crossover.hpp"
#include "scotty_parameters.hpp"
namespace MagicAapSpatial {
// The analyzed 48 kHz, 5.1 STFT branch. Internal slots 6/7 are ambience,
// mapped to the public 5.1 layout by ScottyUpmixer after decorrelation.
class ScottySTFTUpmixer {
public:
    static constexpr std::size_t fftSize=2048, hop=1024, bins=1024, channels=8;
    static constexpr std::size_t latency=fftSize;
    ScottySTFTUpmixer(ScottyParameters parameters, const std::filesystem::path& tables);
    std::array<float,channels> Process(float left,float right);
    void Reset();
    static double AmbientPower(double leftPower,double rightPower,Dsp::Complex crossPower);
    // Offline diagnostic controls; normal playback keeps both stages enabled.
    void DiagnosticBypass(bool decorrelation,bool shelf) {bypassDecorrelation_=decorrelation;bypassShelf_=shelf;}
private:
    void ProcessFrame();
    void AnalyzeStereo();
    void ProcessSpectrum();
    void SynthesizeOverlapAdd();
    void BuildFrequencySmoothing();
    void BuildSteeringTables(const std::filesystem::path& tables);
    float SmoothFrequencyBand(std::span<const float> values,std::size_t bin) const;
    float LookupSteeringGain(const std::vector<float>& table,float ratio,float phase) const;
    struct Band {std::size_t start=0;std::vector<float> weights;float correlation=0,direct=0;};
    ScottyParameters p_;
    Dsp::Radix2Fft fft_{fftSize};
    std::array<float,fftSize> window_{};
    std::array<std::array<float,fftSize>,2> input_{};
    std::array<std::array<Dsp::Complex,fftSize>,8> spectrum_{};
    std::array<std::array<float,fftSize>,8> overlap_{};
    std::array<std::array<float,hop>,8> ready_{};
    std::array<std::array<float,bins>,6> target_{},gain_{};
    std::array<std::array<float,bins>,4> instantaneous_{},statistics_{};
    std::array<std::array<Dsp::Complex,bins>,2> ambient_{};
    std::array<Band,bins> bands_;
    std::vector<float> frontTable_,centerTable_,surroundTable_;
    std::array<std::array<Dsp::AllpassComb,3>,4> allpass_;
    std::array<Dsp::Biquad,4> shelf_;
    std::array<ScottyCrossover,2> crossover_;
    std::array<float,latency> lowDelay_{};
    std::size_t position_=0,lowPosition_=0;
    bool bypassDecorrelation_=false,bypassShelf_=false;
};
}
