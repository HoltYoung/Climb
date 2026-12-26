// SPDX-License-Identifier: GPL-2.0-only
// PID 1 in our private, diskless guest.
#include <unistd.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/reboot.h>
#include "kselftest.h"

int main(void)
{
	if (getpid() != 1)
		return 1;
	/* Let late console printk messages drain before user-mode TAP. */
	usleep(120000);
	setvbuf(stdout, NULL, _IONBF, 0);
	ksft_print_header();
	ksft_set_plan(2);
	const size_t size = 16384;
	int correct = sysconf(_SC_PAGESIZE) == size;
	ksft_test_result(correct, "climb_page_size\n");
	unsigned char *p = mmap(NULL, 3*size, PROT_READ|PROT_WRITE,
				MAP_PRIVATE|MAP_ANONYMOUS, -1, 0);
	int ok = p != MAP_FAILED;
	if (ok) {
		memset(p, 0x53, 3*size);
		ok = !madvise(p+size, size, MADV_DONTNEED);
		for (size_t i=0; i<3*size; i++)
			ok &= p[i] == ((i >= size && i < 2*size) ? 0 : 0x53);
		ok &= !munmap(p, 3*size);
	}
#ifdef CONTROL_FAIL
	ok = 0;
#endif
	ksft_test_result(ok, "climb_discard_page\n");
	ksft_print_cnts();
	puts(ok && correct ? "CLIMB CLEAN" : "CLIMB FAIL");
	reboot(RB_POWER_OFF);
	return 1;
}
