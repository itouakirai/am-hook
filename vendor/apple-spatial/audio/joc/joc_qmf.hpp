#pragma once
#include "joc_frame.hpp"
#include "joc_phase.hpp"
#include "joc_qmf_tables.hpp"
#include "joc_fft64.hpp"

namespace MagicAapSpatial::AppleJoc {
using ParameterMatrix=std::array<float,ParameterBands*MaxDownmixChannels>;
// 0x3a0b50: coefficients are real, but input/output bins are complex. The
// native ARM64 implementation uses an initial multiply, then fused adds.
inline QmfSlot UpmixSlot(std::span<const QmfSlot> channels,const ParameterMatrix& matrix) {
    constexpr float MatrixScale=16.f;
    if(channels.size()!=5 && channels.size()!=7)throw std::invalid_argument("JOC needs five or seven downmix channels");
    QmfSlot output;
    for(unsigned bin=0;bin<QmfBlockSamples;++bin) {
        const unsigned index=Tables::QmfParameterBand[bin]*MaxDownmixChannels;
        float real=channels[0][bin].real*matrix[index],imag=channels[0][bin].imag*matrix[index];
        for(unsigned c=1;c<channels.size();++c) {
            real=std::fma(matrix[index+c],channels[c][bin].real,real);
            imag=std::fma(matrix[index+c],channels[c][bin].imag,imag);
        }
        output[bin]={real*MatrixScale,imag*MatrixScale};
    }
    return output;
}
// Scheduler supplies weight; this routine does not guess frame/update timing.
inline QmfSlot UpmixInterpolatedSlot(std::span<const QmfSlot> channels,
    const ParameterMatrix& previous,const ParameterMatrix& current,float weight) {
    if(channels.size()!=5 && channels.size()!=7)throw std::invalid_argument("JOC needs five or seven downmix channels");
    ParameterMatrix interpolated{};
    const float oldWeight=-(weight+-1.f);
    const unsigned vectorCount=unsigned(ParameterBands*channels.size())&~3u;
    for(unsigned b=0;b<ParameterBands;++b)for(unsigned c=0;c<channels.size();++c) {
        const auto i=b*MaxDownmixChannels+c;
        // Native vector body is fused; its final 3 (5ch) / 1 (7ch)
        // coefficients use separate scalar multiplies and a subtraction.
        if(b*channels.size()+c<vectorCount)
            interpolated[i]=std::fma(weight,current[i],oldWeight*previous[i]);
        else {
            const float now=weight*current[i],old=(weight+-1.f)*previous[i];
            interpolated[i]=now-old;
        }
    }
    return UpmixSlot(channels,interpolated);
}
using QmfTimeBlock=std::array<float,QmfBlockSamples>;
using QmfModulationBlock=std::array<float,2*QmfBlockSamples>;
// Polyphase stages only: modulation/FFT and inverse modulation are separate
// operations. Do not use these alone as a complete analysis/synthesis bank.
class QmfAnalysisPolyphase {
    static constexpr unsigned HistoryBlocks=9;
    std::array<QmfTimeBlock,HistoryBlocks> history_{}; // oldest first
    unsigned oldest_=0;
public:
    void Reset(){history_={};oldest_=0;}
    QmfModulationBlock Process(const QmfTimeBlock& input) {
        QmfModulationBlock output;
        for(unsigned n=0;n<QmfBlockSamples;++n) {
            float even=history_[oldest_][n]*Tables::AnalysisP5[n];
            float odd=history_[(oldest_+1)%HistoryBlocks][n]*Tables::AnalysisP5[QmfBlockSamples+n];
            for(unsigned p=2;p<HistoryBlocks;p+=2)
                even=std::fma(Tables::AnalysisP5[p*QmfBlockSamples+n],history_[(oldest_+p)%HistoryBlocks][n],even);
            for(unsigned p=3;p<HistoryBlocks;p+=2)
                odd=std::fma(Tables::AnalysisP5[p*QmfBlockSamples+n],history_[(oldest_+p)%HistoryBlocks][n],odd);
            odd=std::fma(Tables::AnalysisP5[HistoryBlocks*QmfBlockSamples+n],input[n],odd);
            output[2*(QmfBlockSamples-1-n)]=odd;
            output[2*(QmfBlockSamples-1-n)+1]=even;
        }
        history_[oldest_]=input;oldest_=(oldest_+1)%HistoryBlocks;
        return output;
    }
};
class QmfSynthesisPolyphase {
    static constexpr unsigned HistoryBlocks=9;
    std::array<QmfTimeBlock,HistoryBlocks> history_{};
public:
    void Reset(){history_={};}
    QmfTimeBlock Process(const QmfModulationBlock& input) {
        QmfTimeBlock output;
        for(unsigned n=0;n<QmfBlockSamples;++n) {
            const float even=input[2*n],odd=input[2*n+1];
            const float value=std::fma(Tables::SynthesisP5[n],even,history_[0][n]);
            output[n]=value+value;
            for(unsigned p=0;p<HistoryBlocks-1;++p)
                history_[p][n]=std::fma(Tables::SynthesisP5[(p+1)*QmfBlockSamples+n],p%2?even:odd,history_[p+1][n]);
            history_.back()[n]=odd*Tables::SynthesisP5[HistoryBlocks*QmfBlockSamples+n];
        }
        return output;
    }
};
// Converter's 64-band/mode-zero route, using the original radix-4 stage order.
class QmfBank {
    QmfAnalysisPolyphase analysis_;
    QmfSynthesisPolyphase synthesis_;
public:
    void Reset(){analysis_.Reset();synthesis_.Reset();}
    QmfSlot Analyze(const QmfTimeBlock& pcm) {
        const auto window=analysis_.Process(pcm);
        QmfFft64::Block work;
        for(unsigned n=0;n<QmfBlockSamples;++n) {
            const float a=Tables::Modulation[2*n],b=Tables::Modulation[2*n+1];
            const float x=window[2*n],y=window[2*n+1];
            // 0x5e9090 scales inputs by 2^-6 before its first butterfly.
            work[n]={a*y-b*x,a*x+b*y};
        }
        QmfFft64::Transform(work,true);
        QmfSlot output;
        // ana_post_mini 0x5ebd40: interleave the two FFT ends.
        for(unsigned n=0;n<QmfBlockSamples/2;++n) {
            output[2*n]={work[n].real,-work[n].imag};
            output[2*n+1]={work[QmfBlockSamples-1-n].real,work[QmfBlockSamples-1-n].imag};
        }
        return output;
    }
    QmfTimeBlock Synthesize(const QmfSlot& bins) {
        QmfFft64::Block work;
        for(unsigned n=0;n<QmfBlockSamples/2;++n) {
            work[n]={bins[2*n].real,-bins[2*n].imag};
            work[QmfBlockSamples-1-n]={bins[2*n+1].real,bins[2*n+1].imag};
        }
        QmfFft64::Transform(work); // Native synthesis also uses a forward FFT.
        QmfModulationBlock time;
        for(unsigned n=0;n<QmfBlockSamples;++n) {
            const float a=Tables::Modulation[2*n],b=Tables::Modulation[2*n+1];
            const float real=b*work[n].real+a*work[n].imag;
            const float imag=b*work[n].imag-a*work[n].real;
            time[2*n]=real+real;time[2*n+1]=imag+imag;
        }
        return synthesis_.Process(time);
    }
};
}
