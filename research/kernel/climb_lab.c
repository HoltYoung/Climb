// SPDX-License-Identifier: GPL-2.0-only
// Built into the isolated 16 KiB guest. There is no host module or loader.
#include <kunit/test.h>
#include <linux/ktime.h>
#include <linux/mm.h>
#include <linux/string.h>

#define N (16384 / sizeof(u64))
static u64 a[N] __aligned(16384), b[N] __aligned(16384);
static unsigned int plan, seed;
static int __init parse_plan(char *p) { return !kstrtouint(p, 10, &plan); }
static int __init parse_seed(char *p) { return !kstrtouint(p, 10, &seed); }
__setup("climb_plan=", parse_plan);
__setup("climb_seed=", parse_seed);

/*
 * Bits 0..1: words per group. 2: reverse. 3: test ends first.
 * 4: explicit AArch64 integer EOR. 5: second accumulator.
 * Target: zero, repeated word or equal pages.
 */
static __always_inline u64 delta(u64 x, u64 y, bool assembly)
{
	if (assembly)
		asm("eor %0, %1, %2" : "=r"(x) : "r"(x), "r"(y));
	else
		x ^= y;
	return x;
}
static __always_inline bool grouped(unsigned int code, unsigned int target)
{
	unsigned int width = 2U << (code & 3);
	u64 ref = target == 1 ? a[0] : 0;
	if (code & 8) {
		if (a[0] != (target == 2 ? b[0] : ref) ||
		    a[N-1] != (target == 2 ? b[N-1] : ref))
			return false;
	}
	for (unsigned int k = 0; k < N; k += width) {
		unsigned int offset = (code & 4) ? N-width-k : k;
		u64 r = 0, s = 0;
		#pragma GCC unroll 8
		for (unsigned int j = offset; j < offset+width; j += 2) {
			r |= delta(a[j], target == 2 ? b[j] : ref, code & 16);
			u64 d = delta(a[j+1], target == 2 ? b[j+1] : ref, code & 16);
			if (code & 32)
				s |= d;
			else
				r |= d;
		}
		if (r | s)
			return false;
	}
	return true;
}
/* Compile every permitted shape ahead of time: no code generation at run time. */
#define SHAPE(i) case (i): return grouped((i), (i) >> 6)
#define FOUR(i) SHAPE(i); SHAPE(i+1); SHAPE(i+2); SHAPE(i+3)
#define SIXTEEN(i) FOUR(i); FOUR(i+4); FOUR(i+8); FOUR(i+12)
#define TARGET(i) SIXTEEN(i); SIXTEEN(i+16); SIXTEEN(i+32); SIXTEEN(i+48)
static noinline bool scan(unsigned int code)
{
	switch (code) {
	TARGET(0);
	TARGET(64);
	TARGET(128);
	default: return false;
	}
}
static noinline bool baseline(unsigned int target)
{
	if (target == 2)
		return !memcmp(a, b, sizeof(a));
	u64 ref = target == 1 ? a[0] : 0;
	for (unsigned int i = 0; i < N; ++i)
		if (a[i] != ref)
			return false;
	return true;
}
static void prepare(unsigned int t)
{
	for (unsigned int i = 0; i < N; ++i)
		a[i] = b[i] = t == 0 ? 0 : (t == 1 ? 0xa573a573a573a573ULL : (u64)(i+seed)*0x9e3779b97f4a7c15ULL);
}
static void validate_page(struct kunit *test)
{
	KUNIT_ASSERT_EQ(test, PAGE_SIZE, 16384UL);
	KUNIT_ASSERT_LT(test, plan, 192U);
	unsigned int t = plan >> 6;
	prepare(t);
	KUNIT_ASSERT_TRUE(test, baseline(t));
	KUNIT_ASSERT_TRUE(test, scan(plan));
	for (unsigned int i = 0; i < N; ++i) {
		a[i] ^= 1ULL << ((i + seed) & 63);
		KUNIT_ASSERT_FALSE(test, scan(plan));
		KUNIT_ASSERT_FALSE(test, baseline(t));
		a[i] ^= 1ULL << ((i + seed) & 63);
	}
	pr_info("CLIMB CHECK %u %u 16384 2049\n", plan, seed);
}
static u64 elapsed(unsigned int t, bool candidate, bool match)
{
	unsigned int count = 0;
	u64 start = ktime_get_ns();
	for (unsigned int i = 0; i < 512; i++) {
		barrier();
		count += candidate ? scan(plan) : baseline(t);
	}
	return count == (match ? 512 : 0) ? ktime_get_ns()-start : 0;
}
static void compare_page(struct kunit *test)
{
	unsigned int t = plan >> 6;
	KUNIT_ASSERT_LT(test, plan, 192U);
	for (unsigned int layout = 0; layout < 5; ++layout) {
		unsigned int index = layout == 1 ? 0 : layout == 2 ? N-1 :
			((seed * 2654435761U + layout * 997U) % (N-2)) + 1;
		prepare(t);
		if (layout)
			a[index] ^= 1ULL << (seed & 63);
		for (unsigned int block = 0; block < 8; ++block) {
			u64 ns[4];
			for (unsigned int i = 0; i < 4; ++i) {
				bool candidate = ((i == 1 || i == 2) ^ (block & 1));
				ns[i] = elapsed(t, candidate, !layout);
				KUNIT_ASSERT_GT(test, ns[i], 0ULL);
			}
			pr_info("CLIMB PAIR %u %u %llu %llu %llu %llu\n",
				layout, block, ns[0], ns[1], ns[2], ns[3]);
			cond_resched();
		}
	}
}
static struct kunit_case cases[] = {
	KUNIT_CASE(validate_page), KUNIT_CASE(compare_page), {}
};
static struct kunit_suite suite = { .name = "climb_page", .test_cases = cases };
kunit_test_suite(suite);
