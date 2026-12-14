#pragma once
#include "radix2_fft.hpp"
#include <array>

namespace MagicAapSpatial::Dsp {
// Uniform partitioned overlap-add convolution; no truncation of long room IRs.
// One block of scheduling latency. The exact Apple FFT partition schedule is
// not reproduced. Static kernels implement ordinary linear convolution.
class PartitionedConvolver {
public:
    static constexpr std::size_t block = 128, size = 2 * block;
    explicit PartitionedConvolver(std::span<const float> taps) : fft_(size),
        partitions_((taps.size() + block - 1) / block),
        filters_(partitions_ * size), history_((partitions_ + 1) * size) {
        if (taps.empty()) throw std::invalid_argument("Empty impulse response");
        for (std::size_t p = 0; p < partitions_; ++p) {
            auto h = std::span(filters_).subspan(p * size, size);
            for (std::size_t i = 0; i < block && p * block + i < taps.size(); ++i) h[i] = taps[p * block + i];
            fft_.Transform(h);
        }
    }
    // Preparation only, before processing. The live owner must serialize QueueTaps
    // and Process; these buffers are not a cross-thread publication mechanism.
    void PrepareUpdates() {
        nextFilters_.resize(filters_.size());
        pendingFilters_.resize(filters_.size());
    }
    std::size_t SpectrumSize()const{return partitions_*size;}
    static std::vector<Complex> PrepareSpectrum(std::span<const float> taps,std::size_t count) {
        if(!count||count%size||taps.size()>count/2)throw std::invalid_argument("Invalid prepared spectrum size");
        std::vector<Complex> result(count);Radix2Fft fft(size);
        for(std::size_t p=0;p<count/size;++p){
            auto h=std::span(result).subspan(p*size,size);
            for(std::size_t i=0;i<block&&p*block+i<taps.size();++i)h[i]=taps[p*block+i];
            fft.Transform(h);
        }
        return result;
    }
    // Audio-thread publication: bounded copy into storage allocated at setup.
    void QueueSpectrum(std::span<const Complex> spectrum,std::size_t fadeFrames) {
        if(spectrum.size()!=pendingFilters_.size())throw std::invalid_argument("Prepared spectrum mismatch");
        std::copy(spectrum.begin(),spectrum.end(),pendingFilters_.begin());pendingFade_=fadeFrames;pending_=true;
    }
    // Transfer preallocated storage; caller reclaims the old buffer off-thread.
    void ExchangeSpectrum(std::vector<Complex>& spectrum,std::size_t fadeFrames) {
        if(spectrum.size()!=pendingFilters_.size())throw std::invalid_argument("Prepared spectrum mismatch");
        spectrum.swap(pendingFilters_);pendingFade_=fadeFrames;pending_=true;
    }
    void QueueTaps(std::span<const float> taps, std::size_t fadeFrames) {
        if (pendingFilters_.empty() || taps.empty() || taps.size() > partitions_ * block)
            throw std::invalid_argument("Unprepared or oversized convolver update");
        for (float x : taps) if (!std::isfinite(x))
            throw std::invalid_argument("Nonfinite convolver update");
        std::fill(pendingFilters_.begin(),pendingFilters_.end(),Complex{});
        for (std::size_t p=0;p<partitions_;++p) {
            auto h=std::span(pendingFilters_).subspan(p*size,size);
            for(std::size_t i=0;i<block && p*block+i<taps.size();++i) h[i]=taps[p*block+i];
            fft_.Transform(h);
        }
        pendingFade_=fadeFrames; pending_=true;
    }
    float Process(float x) {
        const float result = output_[position_];
        input_[position_] = x;
        if (++position_ == block) {
            if (pending_ && fadeRemaining_==0) {
                nextFilters_.swap(pendingFilters_);
                // Rebuild the new filter's previous-block overlap using the
                // retained input, not the old filter's overlap or zero history.
                Sum(nextFilters_,(head_+partitions_)%(partitions_+1));
                for(std::size_t i=0;i<block;++i) nextOverlap_[i]=scratch_[block+i].real();
                fadeLength_=pendingFade_;
                // Native time-domain branch starts at (N-1)/N old weight.
                // libAudioDSPCore 0x2b13c9dac. FFT partitioning remains ours.
                fadeRemaining_=fadeLength_ ? fadeLength_-1 : 0;
                pending_=false;
                if(fadeRemaining_==0) {filters_.swap(nextFilters_);overlap_=nextOverlap_;}
            }
            auto h = std::span(history_).subspan(head_ * size, size);
            std::fill(h.begin(), h.end(), Complex{});
            for (std::size_t i = 0; i < block; ++i) h[i] = input_[i];
            fft_.Transform(h);
            Sum(filters_,head_);
            for (std::size_t i = 0; i < block; ++i) {
                output_[i] = scratch_[i].real() + overlap_[i];
                overlap_[i] = scratch_[block + i].real();
            }
            if(fadeRemaining_!=0) {
                Sum(nextFilters_,head_);
                for(std::size_t i=0;i<block;++i) {
                    const float next=scratch_[i].real()+nextOverlap_[i];
                    nextOverlap_[i]=scratch_[block+i].real();
                    const float oldWeight=float(fadeRemaining_)/float(fadeLength_);
                    output_[i]=oldWeight*output_[i]+(1.f-oldWeight)*next;
                    if(fadeRemaining_) --fadeRemaining_;
                }
                if(fadeRemaining_==0) {filters_.swap(nextFilters_);overlap_=nextOverlap_;}
            }
            head_ = (head_ + 1) % (partitions_+1); position_ = 0;
        }
        return result;
    }
    void Reset() {
        std::fill(history_.begin(), history_.end(), Complex{});
        input_.fill(0); output_.fill(0); overlap_.fill(0); position_ = head_ = 0;
        if(fadeRemaining_) filters_.swap(nextFilters_);
        nextOverlap_.fill(0);fadeRemaining_=0;pending_=false;
    }
private:
    void Sum(const std::vector<Complex>& filters,std::size_t newest) {
        scratch_.fill({});
        for(std::size_t p=0;p<partitions_;++p) {
            const auto offset=((newest+partitions_+1-p)%(partitions_+1))*size;
            // Explicit finite-signal complex MAC avoids the general-purpose
            // complex multiplication recovery path and permits SIMD packing.
            // Real input and real IRs have Hermitian spectra. Accumulate DC,
            // positive bins and Nyquist only; reconstruct the redundant half.
            for(std::size_t k=0;k<=size/2;++k) {
                const auto a=history_[offset+k],b=filters[p*size+k],s=scratch_[k];
                scratch_[k]={s.real()+(a.real()*b.real()-a.imag()*b.imag()),
                    s.imag()+(a.real()*b.imag()+a.imag()*b.real())};
            }
        }
        for(std::size_t k=1;k<size/2;++k)scratch_[size-k]=std::conj(scratch_[k]);
        fft_.Transform(scratch_,true);
    }
    Radix2Fft fft_;
    std::size_t partitions_, position_ = 0, head_ = 0;
    std::vector<Complex> filters_, history_;
    std::vector<Complex> nextFilters_,pendingFilters_;
    std::size_t fadeLength_=0,fadeRemaining_=0,pendingFade_=0;
    bool pending_=false;
    std::array<Complex, size> scratch_{};
    std::array<float, block> input_{}, output_{}, overlap_{};
    std::array<float, block> nextOverlap_{};
};

}
