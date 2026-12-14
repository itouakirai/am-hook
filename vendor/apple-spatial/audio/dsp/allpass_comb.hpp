#pragma once
#include <algorithm>
#include <cstddef>
#include <vector>

namespace MagicAapSpatial::Dsp {
// Fixed integer-delay, coefficient-0.3 subset of AudioDSP AllPassComb.
// Native variable/fractional-delay branches are not implemented here.
class AllpassComb {
public:
    explicit AllpassComb(std::size_t delay) : history_(delay) {}
    float Process(float x) {
        // ARM64 AllPassComb 0x477AC8: v=x-g*d; y=d+g*v.
        const float d = history_[position_], v = x - .3f * d;
        history_[position_] = v; position_ = (position_ + 1) % history_.size();
        return d + .3f * v;
    }
    void Reset() { std::fill(history_.begin(), history_.end(), 0.0f); position_ = 0; }
private:
    std::vector<float> history_;
    std::size_t position_ = 0;
};

}
