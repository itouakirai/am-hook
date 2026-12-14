#pragma once
#include "fft_initial_stage.hpp"
#include "fft_middle_stage.hpp"
#include "fft_final_stage.hpp"

namespace MagicAapSpatial::Eac3 {
// Forward 64/128-point split-complex DFT: default CPU dispatch at
// 0x190512CD4 -> 0x190513450. Coefficient setup is a separate dependency.
inline void ForwardComplexFft(std::span<float> real,std::span<float> imag,
    std::span<const float> middleCoefficients,std::span<const float> finalCoefficients) {
    const auto n=real.size();
    // Validate all stages before mutating caller buffers.
    if((n!=64 && n!=128) || imag.size()!=n || middleCoefficients.size()!=n*3/8 ||
        finalCoefficients.size()!=n*3/2)
        throw std::invalid_argument("Invalid forward FFT dimensions");
    InitialFftStage(imag,real,imag,real);
    MiddleFftStage(imag,real,middleCoefficients);
    FinalFftStage(imag,real,finalCoefficients);
}
}
