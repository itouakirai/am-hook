#pragma once
#include "fft_initial_stage.hpp"
#include <cmath>

namespace MagicAapSpatial::Eac3 {
// sub_190426190 for the stride-four final middle stage of 64/128 transforms.
// Each group uses six scalar coefficients. Groups zero and one have native
// special arithmetic; only coefficient 6 is read for group one.
inline void MiddleFftStage(std::span<float> real,std::span<float> imag,
    std::span<const float> coefficients) {
    const auto n=real.size();
    if((n!=64 && n!=128) || imag.size()!=n || coefficients.size()!=n*3/8)
        throw std::invalid_argument("Invalid middle FFT dimensions");
    for(std::size_t group=0;group<n/16;++group) {
        for(std::size_t lane=0;lane<4;++lane) {
            const auto base=16*group+lane;
            std::array<detail::FftComplex,4> x{},y{};
            for(std::size_t j=0;j<4;++j)x[j]={real[base+4*j],imag[base+4*j]};
            if(group==0)y=detail::InitialRadixFour(x);
            else if(group==1) {
                const float c=coefficients[6];
                const float a=x[3].real+x[3].imag,b=x[3].imag-x[3].real;
                const float d=x[1].imag+x[1].real,e=x[1].real-x[1].imag;
                const float f=x[0].real-x[2].imag,g=x[0].real+x[2].imag;
                const float h=e-a,j=e+a,k=d-b,l=d+b;
                const float m=x[0].imag+x[2].real,p=x[0].imag-x[2].real;
                y[0]={std::fma(h,c,f),std::fma(k,c,m)};
                y[1]={std::fma(-h,c,f),std::fma(-k,c,m)};
                y[2]={std::fma(-l,c,g),std::fma(j,c,p)};
                y[3]={std::fma(l,c,g),std::fma(-j,c,p)};
            } else {
                const auto c=coefficients.subspan(group*6,6);
                const float r1=std::fma(-x[1].imag,c[1],x[1].real);
                const float i1=std::fma(x[1].real,c[1],x[1].imag);
                const float r2=std::fma(-x[2].imag,c[3],x[2].real);
                const float i2=std::fma(x[2].real,c[3],x[2].imag);
                const float r3=std::fma(-x[3].imag,c[5],x[3].real);
                const float i3=std::fma(x[3].real,c[5],x[3].imag);
                const float ra=std::fma(r2,c[2],x[0].real),rd=std::fma(-r2,c[2],x[0].real);
                const float ia=std::fma(i2,c[2],x[0].imag),id=std::fma(-i2,c[2],x[0].imag);
                const float rb=std::fma(r3,c[4],r1),re=std::fma(-r3,c[4],r1);
                const float ib=std::fma(i3,c[4],i1),ie=std::fma(-i3,c[4],i1);
                y[0]={std::fma(rb,c[0],ra),std::fma(ib,c[0],ia)};
                y[1]={std::fma(-rb,c[0],ra),std::fma(-ib,c[0],ia)};
                y[2]={std::fma(-ie,c[0],rd),std::fma(re,c[0],id)};
                y[3]={std::fma(ie,c[0],rd),std::fma(-re,c[0],id)};
            }
            for(std::size_t j=0;j<4;++j){real[base+4*j]=y[j].real;imag[base+4*j]=y[j].imag;}
        }
    }
}
}
