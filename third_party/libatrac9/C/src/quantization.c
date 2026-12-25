#include "quantization.h"
#include "tables.h"
#include <string.h>

static void DequantizeQuantUnit(Channel* channel, int band);
static void ScaleSpectrumChannel(Channel* channel);

void DequantizeSpectra(Block* block)
{
	for (int i = 0; i < block->ChannelCount; i++)
	{
		Channel* channel = &block->Channels[i];
		memset(channel->Spectra, 0, sizeof(channel->Spectra));

		for (int j = 0; j < channel->CodedQuantUnits; j++)
		{
			DequantizeQuantUnit(channel, j);
		}
	}
}

static void DequantizeQuantUnit(Channel* channel, int band)
{
	if (band < 0 || band >= MAX_QUANT_UNITS) return;
	const int subBandIndex = QuantUnitToCoeffIndex[band];
	const int subBandCount = QuantUnitToCoeffCount[band];
	const int p = channel->Precisions[band];
	const int pf = channel->PrecisionsFine[band];
	if (p < 0 || p >= 16 || pf < 0 || pf >= 16) return;
	if (subBandIndex < 0 || subBandCount < 0 || subBandIndex + subBandCount > MAX_FRAME_SAMPLES) return;
	const double stepSize = QuantizerStepSize[p];
	const double stepSizeFine = QuantizerFineStepSize[pf];

	for (int sb = 0; sb < subBandCount; sb++)
	{
		const double coarse = channel->QuantizedSpectra[subBandIndex + sb] * stepSize;
		const double fine = channel->QuantizedSpectraFine[subBandIndex + sb] * stepSizeFine;
		channel->Spectra[subBandIndex + sb] = coarse + fine;
	}
}

void ScaleSpectrumBlock(Block* block)
 {
	 for (int i = 0; i < block->ChannelCount; i++)
	 {
		 ScaleSpectrumChannel(&block->Channels[i]);
	 }
 }

static void ScaleSpectrumChannel(Channel* channel)
{
	 const int quantUnitCount = channel->Block->QuantizationUnitCount > MAX_QUANT_UNITS
		 ? MAX_QUANT_UNITS
		 : channel->Block->QuantizationUnitCount;
	 double* spectra = channel->Spectra;

	 for (int i = 0; i < quantUnitCount; i++)
	 {
		 const int sf = channel->ScaleFactors[i];
		 if (sf < 0 || sf >= 32) continue;
		 const int endSb = QuantUnitToCoeffIndex[i + 1] > MAX_FRAME_SAMPLES
			 ? MAX_FRAME_SAMPLES
			 : QuantUnitToCoeffIndex[i + 1];
		 for (int sb = QuantUnitToCoeffIndex[i]; sb < endSb; sb++)
		 {
			 spectra[sb] *= SpectrumScale[sf];
		 }
	 }
 }