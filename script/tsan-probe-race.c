#include <pthread.h>
#include <stdio.h>

static long shared_counter;
#ifdef GUARDED
static pthread_mutex_t counter_lock = PTHREAD_MUTEX_INITIALIZER;
#endif

static void *increment_many_times(void *unused) {
    (void)unused;
    for (int i = 0; i < 100000; i++) {
#ifdef GUARDED
        pthread_mutex_lock(&counter_lock);
#endif
        shared_counter++;
#ifdef GUARDED
        pthread_mutex_unlock(&counter_lock);
#endif
    }
    return NULL;
}

int main(void) {
    pthread_t first, second;
    pthread_create(&first, NULL, increment_many_times, NULL);
    pthread_create(&second, NULL, increment_many_times, NULL);
    pthread_join(first, NULL);
    pthread_join(second, NULL);
    printf("%ld\n", shared_counter);
    return 0;
}
