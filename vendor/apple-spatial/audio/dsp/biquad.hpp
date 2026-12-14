#pragma once
#include "../../src/runtime_config.hpp"
#include <algorithm>
#include <cmath>
#include <numbers>
#include <stdexcept>

namespace MagicAapSpatial::Dsp {
struct Biquad {
    double b0 = 1, b1 = 0, b2 = 0, a1 = 0, a2 = 0, z1 = 0, z2 = 0;
    float Process(float x) {
        const double y = b0 * x + z1;
        z1 = b1 * x - a1 * y + z2; z2 = b2 * x - a2 * y;
        return float(y);
    }
    void Reset() { z1 = z2 = 0; }
    static Biquad LfeLowpass(float hz, float rate = int(Runtime::SampleRate)) {
        // AudioDSP 0x298BFC / 0x4B0E3C / 0x2F7740: float normalized
        // frequency, double coefficient designer, type 1, Q=.70710677f.
        if(!std::isfinite(hz)||hz<=0||!std::isfinite(rate)||rate<=0)
            throw std::invalid_argument("Invalid LFE lowpass frequency");
        const double w=double(std::min((hz+hz)/rate,.99f))*std::numbers::pi;
        const double c=std::cos(w),alpha=std::sin(w)/(2*double(.70710677f)),a0=1+alpha;
        return {(1-c)/(2*a0),(1-c)/a0,(1-c)/(2*a0),-2*c/a0,(1-alpha)/a0};
    }
    static Biquad Lowpass(double hz, double rate = int(Runtime::SampleRate)) {
        const double w = 2 * std::numbers::pi * hz / rate, c = std::cos(w),
            alpha = std::sin(w) / std::sqrt(2.), a0 = 1 + alpha;
        return {(1-c)/(2*a0), (1-c)/a0, (1-c)/(2*a0), -2*c/a0, (1-alpha)/a0};
    }
    static Biquad HighShelf(double hz, double db, double rate = int(Runtime::SampleRate)) {
        const double A = std::pow(10., db / 40), w = 2 * std::numbers::pi * hz / rate,
            c = std::cos(w), beta = std::sin(w) * std::sqrt(2 * A),
            a0 = (A+1) - (A-1)*c + beta;
        return {A*((A+1)+(A-1)*c+beta)/a0, -2*A*((A-1)+(A+1)*c)/a0,
            A*((A+1)+(A-1)*c-beta)/a0, 2*((A-1)-(A+1)*c)/a0,
            ((A+1)-(A-1)*c-beta)/a0};
    }
};

}
