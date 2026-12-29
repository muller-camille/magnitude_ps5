/* SPDX-License-Identifier: GPL-2.0 */
#ifndef _LINUX_PS5_DMAFENCE_H
#define _LINUX_PS5_DMAFENCE_H

#include <linux/init.h>

/* Reserve the ps5_dmafence= window's free memblock ranges (mm/ps5_dmafence.c). */
void __init ps5_dmafence_reserve(void);

#endif
