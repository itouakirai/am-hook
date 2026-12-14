#pragma once
#include <array>
#include <cmath>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// sub_1904C9A10: fused final butterflies, transpose and bit-reversal.
// Coefficients retain sub_1904489A0's six-vector blocks in paired traversal
// order. This helper does not generate the coefficients.
inline void FinalFftStage(std::span<float> real,std::span<float> imag,
    std::span<const float> coefficients) {
    const auto n=real.size(),quarter=n/4,blocks=n/16;
    if((n!=64 && n!=128) || imag.size()!=n || coefficients.size()!=6*quarter)
        throw std::invalid_argument("Invalid final FFT dimensions");
    std::array<float,128> sourceReal{},sourceImag{};
    for(std::size_t i=0;i<n;++i){sourceReal[i]=real[i];sourceImag[i]=imag[i];}
    auto reverse=[blocks](std::size_t index) {
        std::size_t result=0;
        for(auto bits=blocks;bits>1;bits>>=1){result=(result<<1)|(index&1);index>>=1;}
        return result;
    };
    std::size_t coefficientBlock=0;
    auto process=[&](std::size_t destination) {
        const auto source=reverse(destination)*4;
        const auto c=coefficients.subspan(coefficientBlock++*24,24);
        for(std::size_t lane=0;lane<4;++lane) {
            // Two ZIP levels transpose with native quarter order 0,2,1,3.
            const auto sourceQuarter=(lane>>1)|((lane&1)<<1);
            const auto s=source+sourceQuarter*quarter;
            const float r0=sourceReal[s],i0=sourceImag[s];
            const float r1=sourceReal[s+1],i1=sourceImag[s+1];
            const float r2=sourceReal[s+2],i2=sourceImag[s+2];
            const float r3=sourceReal[s+3],i3=sourceImag[s+3];
            const float c1=c[lane],t1=c[4+lane],c2=c[8+lane],t2=c[12+lane];
            const float ratio=c[16+lane],t3=c[20+lane];
            const float a=std::fma(-i1,t1,r1),b=std::fma(r1,t1,i1);
            const float d=std::fma(-i2,t2,r2),e=std::fma(r2,t2,i2);
            const float f=std::fma(-i3,t3,r3),g=std::fma(r3,t3,i3);
            const float ra=std::fma(d,c2,r0),rd=std::fma(-d,c2,r0);
            const float rb=std::fma(f,ratio,a),re=std::fma(-f,ratio,a);
            const float ib=std::fma(g,ratio,b),ie=std::fma(-g,ratio,b);
            const float ia=std::fma(e,c2,i0),id=std::fma(-e,c2,i0);
            const auto o=destination*4+lane;
            real[o]=std::fma(rb,c1,ra);real[o+2*quarter]=std::fma(-rb,c1,ra);
            real[o+quarter]=std::fma(-ie,c1,rd);real[o+3*quarter]=std::fma(ie,c1,rd);
            imag[o]=std::fma(ib,c1,ia);imag[o+2*quarter]=std::fma(-ib,c1,ia);
            imag[o+quarter]=std::fma(re,c1,id);imag[o+3*quarter]=std::fma(-re,c1,id);
        }
    };
    process(0);
    for(std::size_t i=1;i<blocks;++i) {
        auto paired=reverse(i),destination=i;
        if(i>paired)break;
        for(;;) {
            process(destination);
            if(destination==paired)break;
            process(paired);
            destination=reverse(++paired);
        }
    }
}
}
