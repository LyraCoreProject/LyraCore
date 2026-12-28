import time
import unittest

from client_limits import FEWEST_ANSWERS, STOP_MOVING, Answer, Observer, slow_answer


def answers(*seconds):
    return [Answer(value, 0, 0) for value in seconds]


class Client:
    """Answers each ping after `delay`. The first answer brings `waiting` relayed stops, every other one brings one."""

    def __init__(self, delay, waiting=1):
        self.delay, self.waiting = delay, waiting

    def collect(self):
        time.sleep(self.delay)
        stops, self.waiting = self.waiting, 1
        return [(STOP_MOVING, b'')] * stops


class ClientLimitsTest(unittest.TestCase):
    def test_one_slow_answer_among_few_is_not_hidden(self):
        self.assertEqual(slow_answer(answers(0.001, 0.25)), 0.25)

    def test_five_slow_answers_among_a_hundred_count(self):
        self.assertEqual(slow_answer(answers(*[0.001] * 95, *[0.25] * 5)), 0.25)
        self.assertEqual(slow_answer(answers(*[0.001] * 96, *[0.25] * 4)), 0.001)

    def test_a_short_watch_still_returns_enough_answers(self):
        with Observer(Client(0)) as observer:
            self.assertGreaterEqual(len(observer.watch(0)), FEWEST_ANSWERS)

    def test_a_watch_leaves_out_what_waited_before_it(self):
        with Observer(Client(0.001, waiting=500)) as observer:
            observer.watch(0)
            watched = observer.watch(0)
        self.assertEqual(sum(answer.stops for answer in watched), len(watched))

    def test_a_lost_connection_fails_the_watch(self):
        class Lost:
            def collect(self):
                raise SystemExit

        with Observer(Lost()) as observer, self.assertRaisesRegex(AssertionError, 'lost its connection'):
            observer.watch(0)


if __name__ == '__main__':
    unittest.main()
