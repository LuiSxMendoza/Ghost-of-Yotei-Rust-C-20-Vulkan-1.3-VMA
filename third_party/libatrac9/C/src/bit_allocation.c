#include "bit_allocation.h"
#include "tables.h"
#include "utility.h"
#include <string.h>

static unsigned char GradientCurves[48][48];

At9Status CreateGradient(Block* block)
{
	int valueCount = block->GradientEndValue - block->GradientStartValue;
	int unitCount = block->GradientEndUnit - block->GradientStartUnit;

	const int endLimit = block->GradientEndUnit > 31 ? 31 : (block->GradientEndUnit < 0 ? 0 : block->GradientEndUnit);
	for (int i = 0; i < endLimit; i++)
	{
		block->Gradient[i] = block->GradientStartValue;
	}

	const int quLimit = block->QuantizationUnitCount > 30 ? 30 : block->QuantizationUnitCount;
	for (int i = block->GradientEndUnit; i <= quLimit; i++)
	{
		if (i >= 0 && i < 31)
		{
			block->Gradient[i] = block->GradientEndValue;
		}
	}
	if (unitCount <= 0) return ERR_SUCCESS;
	if (unitCount > 48) return ERR_UNPACK_GRAD_END_UNIT_OOB;
	if (valueCount == 0) return ERR_SUCCESS;

	const unsigned char* curve = GradientCurves[unitCount - 1];
	const int curveStart = block->GradientStartUnit < 0 ? 0 : block->GradientStartUnit;
	const int curveEnd = block->GradientEndUnit > 31 ? 31 : block->GradientEndUnit;
	if (valueCount <= 0)
	{
		double scale = (-valueCount - 1) / 31.0;
		int baseVal = block->GradientStartValue - 1;
		for (int i = curveStart; i < curveEnd; i++)
		{
			const int idx = i - block->GradientStartUnit;
			if (idx >= 0 && idx < 48)
			{
				block->Gradient[i] = baseVal - (int)(curve[idx] * scale);
			}
		}
	}
	else
	{
		double scale = (valueCount - 1) / 31.0;
		int baseVal = block->GradientStartValue + 1;
		for (int i = curveStart; i < curveEnd; i++)
		{
			const int idx = i - block->GradientStartUnit;
			if (idx >= 0 && idx < 48)
			{
				block->Gradient[i] = baseVal + (int)(curve[idx] * scale);
			}
		}
	}

	return ERR_SUCCESS;
}

void CalculateMask(Channel* channel)
{
	memset(channel->PrecisionMask, 0, sizeof(channel->PrecisionMask));
	for (int i = 1; i < channel->Block->QuantizationUnitCount; i++)
	{
		const int delta = channel->ScaleFactors[i] - channel->ScaleFactors[i - 1];
		if (delta > 1)
		{
			channel->PrecisionMask[i] += Min(delta - 1, 5);
		}
		else if (delta < -1)
		{
			channel->PrecisionMask[i - 1] += Min(delta * -1 - 1, 5);
		}
	}
}

void CalculatePrecisions(Channel* channel)
{
	Block* block = channel->Block;

	if (block->GradientMode != 0)
	{
		for (int i = 0; i < block->QuantizationUnitCount; i++)
		{
			channel->Precisions[i] = channel->ScaleFactors[i] + channel->PrecisionMask[i] - block->Gradient[i];
			if (channel->Precisions[i] > 0)
			{
				switch (block->GradientMode)
				{
				case 1:
					channel->Precisions[i] /= 2;
					break;
				case 2:
					channel->Precisions[i] = 3 * channel->Precisions[i] / 8;
					break;
				case 3:
					channel->Precisions[i] /= 4;
					break;
				}
			}
		}
	}
	else
	{
		for (int i = 0; i < block->QuantizationUnitCount; i++)
		{
			channel->Precisions[i] = channel->ScaleFactors[i] - block->Gradient[i];
		}
	}

	for (int i = 0; i < block->QuantizationUnitCount; i++)
	{
		if (channel->Precisions[i] < 1)
		{
			channel->Precisions[i] = 1;
		}
	}

	for (int i = 0; i < block->GradientBoundary; i++)
	{
		channel->Precisions[i]++;
	}

	const int quCount = block->QuantizationUnitCount > MAX_QUANT_UNITS
		? MAX_QUANT_UNITS
		: (block->QuantizationUnitCount < 0 ? 0 : block->QuantizationUnitCount);
	for (int i = 0; i < quCount; i++)
	{
		channel->PrecisionsFine[i] = 0;
		if (channel->Precisions[i] > 15)
		{
			int fine = channel->Precisions[i] - 15;
			if (fine > 15) fine = 15;
			channel->PrecisionsFine[i] = fine;
			channel->Precisions[i] = 15;
		}
	}
}

static const unsigned char BaseCurve[48] =
{
	1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 11, 12, 13,
	15, 16, 18, 19, 20, 21, 22, 23, 24, 25, 26, 26, 27, 27, 28, 28, 28, 29, 29,
	29, 29, 30, 30, 30, 30
};

void GenerateGradientCurves()
{
	const int baseLength = sizeof(BaseCurve) / sizeof(BaseCurve[0]);	

	for (int length = 1; length <= baseLength; length++)
	{
		for (int i = 0; i < length; i++)
		{
			GradientCurves[length - 1][i] = BaseCurve[i * baseLength / length];
		}
	}
}
