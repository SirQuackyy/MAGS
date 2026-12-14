#pragma once
#include <stdint.h>

char * _Nullable mags_layout(uint32_t mode, uint32_t width, uint32_t height, uint32_t seed, uint32_t density);
void mags_layout_free(char * _Nullable value);
