#pragma once
#include <algorithm>
#include <cmath>
#include <complex>
#include <cstddef>
#include <numbers>
#include <span>
#include <stdexcept>
#include <vector>

namespace MagicAapSpatial::Dsp {
using Complex = std::complex<float>;
constexpr float pi = std::numbers::pi_v<float>;

// Unnormalised forward transform, 1/N inverse. Plans and scratch are allocated
// during preparation, never by Transform or the audio processing methods.
class Radix2Fft {
public:
    explicit Radix2Fft(std::size_t n) : n_(n), reverse_(n), roots_(n / 2) {
        if (n < 2 || (n & (n - 1))) throw std::invalid_argument("FFT size must be a power of two");
        for (std::size_t i = 0; i < n; ++i) {
            std::size_t v = i, r = 0;
            for (auto bits = n; bits > 1; bits >>= 1) { r = (r << 1) | (v & 1); v >>= 1; }
            reverse_[i] = r;
        }
        for (std::size_t i = 0; i < roots_.size(); ++i)
            roots_[i] = std::polar(1.f, -2.f * pi * float(i) / float(n));
    }
    void Transform(std::span<Complex> x, bool inverse = false) const {
        if (x.size() != n_) throw std::invalid_argument("FFT buffer size");
        for (std::size_t i = 0; i < n_; ++i) if (reverse_[i] > i) std::swap(x[i], x[reverse_[i]]);
        for (std::size_t len = 2; len <= n_; len *= 2) {
            const auto rootStride=n_/len;
            for (std::size_t base = 0; base < n_; base += len) {
                for (std::size_t j = 0,root=0; j < len / 2; ++j,root+=rootStride) {
                    const auto w = inverse ? std::conj(roots_[root]) : roots_[root];
                    const auto a = x[base + j], source = x[base + j + len / 2];
                    // Audio and prepared kernels are finite. Spell out the
                    // product to avoid std::complex's infinity-recovery slow
                    // path in every butterfly; keep the same operation order.
                    const Complex b{w.real()*source.real()-w.imag()*source.imag(),
                        w.real()*source.imag()+w.imag()*source.real()};
                    x[base + j] = a + b; x[base + j + len / 2] = a - b;
                }
            }
        }
        if (inverse) for (auto& v : x) v /= float(n_);
    }
private:
    std::size_t n_;
    std::vector<std::size_t> reverse_;
    std::vector<Complex> roots_;
};

}
