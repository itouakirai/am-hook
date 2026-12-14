#pragma once
#include "joc_fft64_tables.hpp"
#include <bit>
#include <cmath>

namespace MagicAapSpatial::AppleJoc {
// DLB_r4_fft_64 / _s (0x5e9dd8 / 0x5e9e68). The scratch layout
// consists of four real lanes followed by four imaginary lanes.
class QmfFft64 {
public:
    struct Value {float real,imag;};
    using Block=std::array<Value,64>;
private:
    static Value Rotate(Value x,unsigned branch,unsigned index) {
        const float c=std::bit_cast<float>(Tables::Fft64Twiddles[2*branch][index]);
        const float s=std::bit_cast<float>(Tables::Fft64Twiddles[2*branch+1][index]);
        return {std::fma(-s,x.imag,c*x.real),std::fma(s,x.real,c*x.imag)};
    }
    // Intermediate storage order is 0,2,1,3, as in first4 and mid_fwd_pass.
    static std::array<Value,4> Butterfly(const std::array<Value,4>& x) {
        const float ar=x[0].real+x[2].real,br=x[1].real+x[3].real;
        const float cr=x[0].real-x[2].real,dr=x[1].real-x[3].real;
        const float ai=x[0].imag+x[2].imag,bi=x[1].imag+x[3].imag;
        const float ci=x[0].imag-x[2].imag,di=x[1].imag-x[3].imag;
        return {{{ar+br,ai+bi},{ar-br,ai-bi},{cr+di,ci-dr},{cr-di,ci+dr}}};
    }
public:
    static void Transform(Block& data,bool scaled=false) {
        std::array<float,128> scratch;
        for(unsigned n=0;n<16;++n) {
            std::array<Value,4> x;
            for(unsigned j=0;j<4;++j) {
                x[j]=data[n+16*j];
                if(scaled){x[j].real*=1.f/64;x[j].imag*=1.f/64;}
            }
            const auto y=Butterfly(x);
            for(unsigned j=0;j<4;++j) {
                const auto p=32*j+8*(n/4)+n%4;
                scratch[p]=y[j].real;scratch[p+4]=y[j].imag;
            }
        }
        for(unsigned group=0;group<4;++group)for(unsigned lane=0;lane<4;++lane) {
            std::array<Value,4> x;
            for(unsigned j=0;j<4;++j) {
                const auto p=32*group+8*j+lane;
                x[j]={scratch[p],scratch[p+4]};
                if(group && j)x[j]=Rotate(x[j],j-1,group);
            }
            const auto y=Butterfly(x);
            for(unsigned j=0;j<4;++j) {
                const auto p=32*group+8*j+lane;
                scratch[p]=y[j].real;scratch[p+4]=y[j].imag;
            }
        }
        constexpr unsigned Reverse2[]{0,2,1,3};
        for(unsigned group=0;group<4;++group)for(unsigned lane=0;lane<4;++lane) {
            std::array<Value,4> x;
            for(unsigned j=0;j<4;++j) {
                const auto p=32*group+8*lane+j;
                x[j]={scratch[p],scratch[p+4]};
                if(j)x[j]=Rotate(x[j],j-1,4*group+lane);
            }
            const auto y=Butterfly(x);
            const auto base=Reverse2[group]+4*Reverse2[lane];
            for(unsigned j=0;j<4;++j)data[base+16*Reverse2[j]]=y[j];
        }
    }
};
}
