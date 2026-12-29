/* getentropy(3) appeared in FreeBSD 12, and the console's libc (FreeBSD 11's) declares none.
 * build.sh forces this declaration into aws-lc, which seeds its generator from it;
 * magnitude-ps5-server defines it (server/src/entropy.rs). */
#ifndef MAGNITUDE_PS5_GETENTROPY_H
#define MAGNITUDE_PS5_GETENTROPY_H

/* aws-lc's assembly is preprocessed with the same flags. */
#ifndef __ASSEMBLER__
#include <stddef.h>

int getentropy(void *buffer, size_t length);
#endif

#endif
