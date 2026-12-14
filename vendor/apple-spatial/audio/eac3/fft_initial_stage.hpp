#pragma once
#include <array>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
namespace detail {
struct FftComplex { float real,imag; };
// Positive-sign radix four, in native 0,2,1,3 order. The forward DFT
// dispatcher exchanges real/imaginary arguments before entering these kernels.
inline std::array<FftComplex,4> InitialRadixFour(const std::array<FftComplex,4>& x) {
    const float ra=x[0].real+x[2].real,rb=x[1].real+x[3].real;
    const float rd=x[0].real-x[2].real,re=x[1].real-x[3].real;
    const float ia=x[0].imag+x[2].imag,ib=x[1].imag+x[3].imag;
    const float id=x[0].imag-x[2].imag,ie=x[1].imag-x[3].imag;
    return {{{ra+rb,ia+ib},{ra-rb,ia-ib},{rd-ie,id+re},{rd+ie,id-re}}};
}
}
// sub_19042F9B0 / sub_190433B40, the initial stages selected by
// sub_190513450 for 64 / 128 complex values. Split arrays, native argument
// order. Exact input/output aliasing is supported; partial overlap is not.
inline void InitialFftStage(std::span<const float> real,std::span<const float> imag,
    std::span<float> outReal,std::span<float> outImag) {
    const auto n=real.size();
    if((n!=64 && n!=128) || imag.size()!=n || outReal.size()!=n || outImag.size()!=n)
        throw std::invalid_argument("Invalid initial FFT dimensions");
    const unsigned radix=n==64?4:8;
    const auto stride=n/radix;
    constexpr float inverseSqrtTwo=0x1.6a09e6p-1f;
    for(std::size_t i=0;i<stride;++i) {
        std::array<detail::FftComplex,8> x{};
        for(unsigned j=0;j<radix;++j)x[j]={real[i+j*stride],imag[i+j*stride]};
        std::array<detail::FftComplex,8> y{};
        if(radix==4) {
            const auto a=detail::InitialRadixFour({x[0],x[1],x[2],x[3]});
            for(unsigned j=0;j<4;++j)y[j]=a[j];
        } else {
            const auto even=detail::InitialRadixFour({x[0],x[2],x[4],x[6]});
            const auto odd=detail::InitialRadixFour({x[1],x[3],x[5],x[7]});
            y[0]={even[0].real+odd[0].real,even[0].imag+odd[0].imag};
            y[1]={even[0].real-odd[0].real,even[0].imag-odd[0].imag};
            y[2]={even[1].real-odd[1].imag,even[1].imag+odd[1].real};
            y[3]={even[1].real+odd[1].imag,even[1].imag-odd[1].real};
            const float r1=(odd[2].real-odd[2].imag)*inverseSqrtTwo;
            const float i1=(odd[2].real+odd[2].imag)*inverseSqrtTwo;
            const float r3=(odd[3].real+odd[3].imag)*inverseSqrtTwo;
            const float i3=(odd[3].real-odd[3].imag)*inverseSqrtTwo;
            y[4]={even[2].real+r1,even[2].imag+i1};
            y[5]={even[2].real-r1,even[2].imag-i1};
            y[6]={even[3].real-r3,even[3].imag+i3};
            y[7]={even[3].real+r3,even[3].imag-i3};
        }
        for(unsigned j=0;j<radix;++j) {
            outReal[i+j*stride]=y[j].real;outImag[i+j*stride]=y[j].imag;
        }
    }
}
}
