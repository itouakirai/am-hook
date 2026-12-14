#include "../../src/runtime_config.hpp"
#include "scotty_stft_upmixer.hpp"
#include "../assets_io/apple_asset.hpp"
#include <bit>
#include <cstring>

namespace MagicAapSpatial {
using namespace Dsp;
namespace {
constexpr float epsilon=2.220446e-16f;
float Db(float value) {return std::pow(10.f,value/20.f);}
}
ScottySTFTUpmixer::ScottySTFTUpmixer(ScottyParameters parameters,const std::filesystem::path& tables) : p_(parameters),
    allpass_{{{AllpassComb(105),AllpassComb(116),AllpassComb(17)},
              {AllpassComb(105),AllpassComb(116),AllpassComb(17)},
              {AllpassComb(105),AllpassComb(116),AllpassComb(17)},
              {AllpassComb(105),AllpassComb(116),AllpassComb(17)}}},
    crossover_{ScottyCrossover(p_.value[27]),ScottyCrossover(p_.value[27])} {
    for(std::size_t i=0;i<fftSize;++i) window_[i]=std::sqrt(.5f-.5f*std::cos(2*pi*float(i)/fftSize));
    for(auto& s:shelf_) s=Biquad::HighShelf(7000,p_.value[24]!=0?p_.value[25]:0);
    BuildFrequencySmoothing();BuildSteeringTables(tables);Reset();
}
void ScottySTFTUpmixer::Reset() {
    for(auto& a:input_) a.fill(0);
    for(auto& a:overlap_) a.fill(0);
    for(auto& a:ready_) a.fill(0);
    for(auto& a:statistics_) a.fill(0);
    for(auto& a:gain_) a.fill(0);
    gain_[0].fill(1);gain_[1].fill(1);
    for(auto& channel:allpass_) for(auto& a:channel) a.Reset();
    for(auto& s:shelf_) s.Reset();for(auto& s:crossover_) s.Reset();
    lowDelay_.fill(0);position_=lowPosition_=0;
}
double ScottySTFTUpmixer::AmbientPower(double l,double r,Complex c) {
    // Smaller eigenvalue of [[PL, C*], [C, PR]], clamped for roundoff.
    return std::max(0.,.5*(l+r-std::sqrt((l-r)*(l-r)+4.*std::norm(std::complex<double>(c)))));
}
void ScottySTFTUpmixer::BuildFrequencySmoothing() {
    // 0x436B3C / x86 0x497990: log-frequency Hann weights, 15% peak
    // trimming, capped bandwidth above approximately 8 kHz, and bandwidth-
    // dependent correlation smoothing. DC uses a single bin.
    const float width=std::clamp(p_.value[8],0.f,1.f),low=std::exp2(-width/2),high=std::exp2(width/2);
    const auto cap=std::max(2,int(std::round(float(bins)*16000/int(Runtime::SampleRate))));
    const int pivot=float(cap+1)/cap<=high?cap:0;
    for(std::size_t k=0;k<bins;++k) {
        auto& band=bands_[k];band.start=k;band.weights={1};
        if(k && width>0) {
            const float a=k<std::size_t(pivot)?float(k)*low:float(k)+float(pivot)*(low-1),
                        b=k<std::size_t(pivot)?float(k)*high:float(k)+float(pivot)*(high-1);
            const int begin=std::max(1,int(std::ceil(a))),end=std::min(int(bins)-1,int(std::floor(b)));
            if(end>=begin && b>a) {
                std::vector<float> w;
                for(int j=begin;j<=end;++j) {
                    const float x=(std::log(float(j))-std::log(a))/(std::log(b)-std::log(a)+epsilon);
                    w.push_back((.5f-.5f*std::cos(2*pi*x))*(std::log(float(j)+.5f)-std::log(float(j)-.5f)));
                }
                const float peak=*std::max_element(w.begin(),w.end());
                if(peak>0) {
                    std::size_t first=0,last=w.size();
                    while(first<last && w[first]<.15f*peak) ++first;
                    while(last>first && w[last-1]<.15f*peak) --last;
                    float total=0;for(auto j=first;j<last;++j) total+=w[j];
                    if(total>0) {
                        band.start=begin+first;band.weights.assign(w.begin()+first,w.begin()+last);
                        for(auto& v:band.weights) v/=total;
                    }
                }
            }
        }
        const auto peak=*std::max_element(band.weights.begin(),band.weights.end());
        band.correlation=std::max(std::exp(-float(hop)/(int(Runtime::SampleRate)*p_.value[10])),
                                  std::exp(-float(hop)/(int(Runtime::SampleRate)*p_.value[9]*peak)));
        const float hz=float(k)*int(Runtime::SampleRate)/fftSize;
        const float t=std::clamp((hz-p_.value[17])/(p_.value[18]-p_.value[17]),0.f,1.f);
        const float tau=p_.value[15]*(1-t)+p_.value[16]*t;
        band.direct=std::exp(-float(hop)/(int(Runtime::SampleRate)*tau));
    }
}
void ScottySTFTUpmixer::BuildSteeringTables(const std::filesystem::path& tables) {
    const auto data=ReadAsset(tables);
    if(data.size()!=8+7371*8+24 || std::memcmp(data.data(),"SCTYTB01",8))
        throw std::runtime_error("Invalid ScottySTFTUpmixer steering tables");
    frontTable_.resize(7371);centerTable_.resize(7371);surroundTable_.resize(7371);
    const bool center=p_.value[2]!=0 && p_.value[29]==0, surround=p_.value[3]!=0;
    for(std::size_t phase=0;phase<91;++phase) for(std::size_t ratio=0;ratio<81;++ratio) {
        const auto i=phase*81+ratio;float originalFront,originalSurround;
        std::memcpy(&originalFront,data.data()+8+i*4,4);
        std::memcpy(&originalSurround,data.data()+8+7371*4+i*4,4);
        if(!std::isfinite(originalFront)||!std::isfinite(originalSurround)) throw std::runtime_error("Invalid steering float");
        float c=0,f=1;
        if(center) {
            const float a=Db((float(ratio)*2/80-1)*40),angle=std::asin((a-1)/(a+1));
            const float minimum=std::min(.9949874f,Db(p_.value[23]));
            c=minimum+(.9949874f-minimum)*std::exp(-float(phase*2)/(2*p_.value[22])
                 -std::pow(std::abs(angle),p_.value[21])/(2*p_.value[20]));
            f=std::pow(std::max(0.f,1-std::pow(c,p_.value[19])),1/p_.value[19]);
        }
        if(surround) f*=originalFront;
        f=std::max(.01f,f);
        frontTable_[i]=f*f;centerTable_[i]=c;surroundTable_[i]=surround?originalSurround:0;
    }
}
float ScottySTFTUpmixer::SmoothFrequencyBand(std::span<const float> values,std::size_t k) const {
    const auto& b=bands_[k];float result=0;
    for(std::size_t j=0;j<b.weights.size();++j) result+=b.weights[j]*values[b.start+j];
    return result;
}
float ScottySTFTUpmixer::LookupSteeringGain(const std::vector<float>& table,float ratio,float phase) const {
    const auto row=std::size_t(std::nearbyint(std::clamp(phase/pi,0.f,1.f)*90));
    const auto column=std::size_t(std::clamp(ratio,0.f,1.f)*80+.5f);
    return table[std::min(std::size_t(7370),row*81+column)];
}
void ScottySTFTUpmixer::ProcessFrame() {
    AnalyzeStereo();
    ProcessSpectrum();
    SynthesizeOverlapAdd();
    for(auto& a:input_) std::copy(a.begin()+hop,a.end(),a.begin());
}
void ScottySTFTUpmixer::AnalyzeStereo() {
    for(int channel=0;channel<2;++channel) {
        for(std::size_t i=0;i<fftSize;++i) spectrum_[channel][i]=input_[channel][i]*window_[i];
        fft_.Transform(spectrum_[channel]);
    }
}
void ScottySTFTUpmixer::ProcessSpectrum() {
    // vDSP_zvcmul(L,R) is conj(L)*R. Preserve this convention in crossfeed.
    for(std::size_t k=0;k<bins;++k) {
        instantaneous_[0][k]=std::norm(spectrum_[0][k]);instantaneous_[1][k]=std::norm(spectrum_[1][k]);
        const auto c=std::conj(spectrum_[0][k])*spectrum_[1][k];
        instantaneous_[2][k]=c.real();instantaneous_[3][k]=c.imag();
    }
    for(int q=0;q<4;++q) for(std::size_t k=0;k<bins;++k) {
        const auto a=bands_[k].correlation;
        statistics_[q][k]=a*statistics_[q][k]+(1-a)*SmoothFrequencyBand(instantaneous_[q],k);
    }
    const float amount=p_.value[12],crossTalk=p_.value[13],leak=p_.value[11];
    for(std::size_t k=0;k<bins;++k) {
        const float pl=statistics_[0][k],pr=statistics_[1][k];
        const Complex c{statistics_[2][k],statistics_[3][k]},l=spectrum_[0][k],r=spectrum_[1][k];
        const float a=float(AmbientPower(pl,pr,c));
        const float dl=std::sqrt(std::max(0.f,pl-a)/(pl+epsilon)),dr=std::sqrt(std::max(0.f,pr-a)/(pr+epsilon));
        const auto coherence=c/std::sqrt(pl*pr+epsilon);
        const float denominator=std::max(0.f,1+(crossTalk*crossTalk-2*crossTalk)*std::norm(coherence));
        const float gl=std::sqrt(a/(pl*denominator+epsilon)),gr=std::sqrt(a/(pr*denominator+epsilon));
        ambient_[0][k]=amount*(gl*l-crossTalk*gr*std::conj(coherence)*r);
        ambient_[1][k]=amount*(gr*r-crossTalk*gl*coherence*l);
        const float powerRatio=((1-leak)*std::max(0.f,pr-a)+leak*pr+epsilon)/
                               ((1-leak)*std::max(0.f,pl-a)+leak*pl+epsilon);
        const float ratio=std::clamp(.5f+.0125f*10*std::log10(powerRatio),0.f,1.f),phase=std::abs(std::arg(c));
        target_[0][k]=std::sqrt(std::max(0.f,LookupSteeringGain(frontTable_,1-ratio,phase)*dl*dl+(1-amount*amount)*(1-dl*dl)));
        target_[1][k]=std::sqrt(std::max(0.f,LookupSteeringGain(frontTable_,ratio,phase)*dr*dr+(1-amount*amount)*(1-dr*dr)));
        target_[2][k]=LookupSteeringGain(centerTable_,ratio,phase)*Db(p_.value[1]);
        target_[3][k]=target_[2][k];
        target_[4][k]=LookupSteeringGain(surroundTable_,1-ratio,phase)*((1-leak)*dl+leak);
        target_[5][k]=LookupSteeringGain(surroundTable_,ratio,phase)*((1-leak)*dr+leak);
        // Temporarily store the direct fractions for center's post-smoothing gain.
        instantaneous_[0][k]=dl;instantaneous_[1][k]=dr;
    }
    for(int q=0;q<6;++q) for(std::size_t k=0;k<bins;++k) {
        float value=SmoothFrequencyBand(target_[q],k);
        if(q==2||q==3) value*=((1-leak)*instantaneous_[q-2][k]+leak);
        const auto alpha=bands_[k].direct;
        gain_[q][k]=alpha*gain_[q][k]+(1-alpha)*value;
    }
    for(std::size_t k=0;k<bins;++k) {
        const auto l=spectrum_[0][k],r=spectrum_[1][k];
        spectrum_[0][k]=l*gain_[0][k];spectrum_[1][k]=r*gain_[1][k];
        spectrum_[2][k]=(l*gain_[2][k]+r*gain_[3][k])*.70710677f;
        spectrum_[3][k]=0;spectrum_[4][k]=l*gain_[4][k];spectrum_[5][k]=r*gain_[5][k];
        spectrum_[6][k]=ambient_[0][k];spectrum_[7][k]=ambient_[1][k];
        if(p_.value[29]!=0) {
            // ECE 0x43A7D8: complex quadratic root, phase agreement gate,
            // subtract common signal from fronts, then sqrt(2) center gain.
            const std::complex<double> fl=spectrum_[0][k],fr=spectrum_[1][k],sum=fl+fr;
            auto divisor=sum*sum;
            if(std::abs(divisor.real())<epsilon) divisor.real(std::copysign(double(epsilon),divisor.real()));
            const auto root=std::sqrt(std::complex<double>(.25)-fl*fr/divisor);
            const double gate=.5+.5*(fl.real()*fr.real()+fl.imag()*fr.imag())/
                std::max(double(epsilon),std::abs(fl)*std::abs(fr));
            const double factor=std::min(std::abs(.5+root),std::abs(.5-root))*std::clamp(gate,0.,1.)*p_.value[30]/100;
            const Complex center=Complex(sum*factor);
            spectrum_[0][k]-=center;spectrum_[1][k]-=center;
            spectrum_[2][k]=center*(Db(p_.value[1])*1.4142135f);
        }
    }
}
void ScottySTFTUpmixer::SynthesizeOverlapAdd() {
    for(int channel=0;channel<8;++channel) {
        // vDSP's packed Nyquist value bypasses spectral steering in L/R only.
        if(channel>=2) spectrum_[channel][bins]=0;
        spectrum_[channel][0].imag(0);
        for(std::size_t k=1;k<bins;++k) spectrum_[channel][fftSize-k]=std::conj(spectrum_[channel][k]);
        fft_.Transform(spectrum_[channel],true);
        for(std::size_t i=0;i<hop;++i) {
            ready_[channel][i]=overlap_[channel][i]+spectrum_[channel][i].real()*window_[i];
            overlap_[channel][i]=spectrum_[channel][hop+i].real()*window_[hop+i];
        }
    }
}
std::array<float,8> ScottySTFTUpmixer::Process(float left,float right) {
    const auto l=p_.value[4]!=0?crossover_[0].Process(left):std::array<float,2>{0,left};
    const auto r=p_.value[4]!=0?crossover_[1].Process(right):std::array<float,2>{0,right};
    input_[0][hop+position_]=l[1];input_[1][hop+position_]=r[1];
    std::array<float,8> result{};
    for(int c=0;c<4;++c) result[c]=ready_[c][position_];
    for(int c=0;c<4;++c) {
        float v=ready_[c+4][position_];if(!bypassDecorrelation_)for(auto& filter:allpass_[c]) v=filter.Process(v);
        if(!bypassShelf_)v=shelf_[c].Process(v);
        v*=Db(p_.value[31]);result[4+c]=v;
    }
    // 0x43824C-0x43826C scales the summed low bands by saved LFE gain * sqrt(.1).
    result[3]=lowDelay_[lowPosition_];
    lowDelay_[lowPosition_]=(l[0]+r[0])*.3162277638912201f*Db(p_.value[33])*(p_.value[32]!=0?1.f:0.f);
    lowPosition_=(lowPosition_+1)%latency;
    if(++position_==hop) {ProcessFrame();position_=0;}
    return result;
}
}
